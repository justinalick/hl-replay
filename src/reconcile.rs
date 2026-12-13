//! Replay with reconciliation (DESIGN.md section 6, decision D1).
//!
//! Oxford data has no snapshots, so a replay is checked at two levels, both
//! fatal:
//!
//! 1. Book invariants after every block: list and level structure, no order
//!    of size zero left resting, best bid below best ask.
//! 2. Cross-stream consistency per event: every add matches its `open` or
//!    `triggered` status (side, price, size), every remove has a terminal
//!    status, every fill is the next trade of the trade file (order, price,
//!    size) and carries that trade's time, no trade is left over, a size cut
//!    that is not a trade belongs to a reduce-only order, no fill trades
//!    through a better-priced resting order, joined time never goes
//!    backwards, every in-range ALO open produces an add, and no order
//!    outlives its terminal status.
//!
//! Level 3 (snapshot equality) is [`crate::Snapshot::diff`], used wherever a
//! snapshot exists.

use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::book::Book;
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::num::Scale;
use crate::oxford::join::{JoinIssue, Joined};
use crate::oxford::status::{StatusRecord, status_id, tif_id};

/// A failed check, with enough context to debug it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// Which check failed.
    pub check: &'static str,
    /// Event index in the source stream, if the failure is tied to one.
    pub seq: Option<u64>,
    /// Order id, if any.
    pub oid: Option<u64>,
    /// What was expected and what was found.
    pub detail: String,
    /// The level around the failure, queue order, if relevant.
    pub context: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "reconciliation failed: {}", self.check)?;
        if let Some(s) = self.seq {
            write!(f, " at event {s}")?;
        }
        if let Some(o) = self.oid {
            write!(f, ", oid {o}")?;
        }
        write!(f, "\n  {}", self.detail)?;
        if !self.context.is_empty() {
            write!(f, "\n  level: {}", self.context)?;
        }
        Ok(())
    }
}

impl std::error::Error for Violation {}

/// Counts from a passing replay.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Events applied.
    pub events: usize,
    /// Blocks checked: groups of events with one block time.
    pub blocks: usize,
    /// Of those, blocks whose events are not one sorted run, so the replay
    /// splits them into several batches (see [`crate::replay::Batch`]).
    pub blocks_with_several_batches: usize,
    /// User cancels that are the first half of a modify.
    pub modifies: usize,
    /// Seed orders inserted before the first event.
    pub seeds: usize,
    /// Seeds whose size is only an upper bound.
    pub seeds_size_uncertain: usize,
    /// Adds whose size is below the status size (partially filled on arrival).
    pub adds_partially_filled_on_arrival: usize,
    /// Triggered position TP/SL adds whose status size is 0 (whole position).
    pub adds_position_sized: usize,
    /// Removes by reason: (fill, cancel).
    pub removes: (usize, usize),
    /// Fills, each matched to its trade.
    pub fills: usize,
    /// Size cuts that are not trades (reduce-only orders clipped to the
    /// position).
    pub resizes: usize,
    /// Of those, cuts on orders with no status in the window, so the
    /// reduce-only flag could not be checked.
    pub resizes_unverified: usize,
    /// Orders resting at the end.
    pub resting_at_end: usize,
}

/// Replay joined Oxford events with full reconciliation.
///
/// # Errors
///
/// Returns the first [`Violation`]: a book error, a broken invariant at a block
/// boundary, or an event that disagrees with its order status or its trade.
pub fn replay_oxford(
    joined: &Joined,
    statuses: &[StatusRecord],
    scale: Scale,
) -> Result<(Book, Report), Violation> {
    if let Some(issue) = joined.issues.first() {
        return Err(join_violation(issue));
    }
    let mut entry: HashMap<u64, &StatusRecord> = HashMap::new();
    let mut any: HashMap<u64, &StatusRecord> = HashMap::new();
    let mut terminal_ts: HashMap<u64, u64> = HashMap::new();
    for r in statuses {
        any.entry(r.oid).or_insert(r);
        match r.status_id {
            status_id::TRIGGERED => {
                entry.insert(r.oid, r);
            }
            status_id::OPEN => {
                entry.entry(r.oid).or_insert(r);
            }
            _ => {}
        }
        if r.is_terminal() {
            terminal_ts.entry(r.oid).or_insert(r.ts);
        }
    }

    let mut book = Book::with_capacity(joined.seeds.len() + 4096, 1024);
    let mut report = Report {
        seeds: joined.seeds.len(),
        modifies: joined.modifies,
        ..Report::default()
    };
    for s in &joined.seeds {
        report.seeds_size_uncertain += usize::from(s.sz_uncertain);
        book.add(s.oid, s.side, s.px, s.sz, None)
            .map_err(|e| Violation {
                check: "seed insert",
                seq: None,
                oid: Some(s.oid),
                detail: e.to_string(),
                context: String::new(),
            })?;
    }

    let skipped = match_time_cancels(&joined.events);
    let mut added = HashSet::new();
    let mut group_ts = None;
    // Class of the previous event, and whether the class has dropped inside
    // the current block.
    let (mut prev_class, mut split) = (Class::ORDER[0], false);
    for e in &joined.events {
        if group_ts.is_some_and(|t| t != e.ts_ns) {
            check_group(&book, e.seq)?;
            report.blocks += 1;
            report.blocks_with_several_batches += usize::from(split);
            (prev_class, split) = (Class::ORDER[0], false);
        }
        group_ts = Some(e.ts_ns);
        split |= e.class < prev_class;
        prev_class = e.class;
        cross_check(e, &entry, &any, scale, &mut report)?;
        check_price_priority(&book, e, &skipped)?;
        book.apply(e).map_err(|err| Violation {
            check: "book operation",
            seq: Some(e.seq),
            oid: Some(e.oid),
            detail: err.to_string(),
            context: level_context(&book, e),
        })?;
        if matches!(e.kind, EventKind::Add { .. }) {
            added.insert(e.oid);
        }
    }
    if group_ts.is_some() {
        check_group(&book, u64::MAX)?;
        report.blocks += 1;
        report.blocks_with_several_batches += usize::from(split);
    }

    check_alo_coverage(joined, statuses, &added)?;
    if let Some(last_ts) = group_ts {
        check_no_stale_orders(&book, &joined.seeds, &joined.events, &terminal_ts, last_ts)?;
    }
    report.events = joined.events.len();
    report.resting_at_end = book.len();
    Ok((book, report))
}

fn join_violation(issue: &JoinIssue) -> Violation {
    let (check, seq, oid, detail) = match issue {
        JoinIssue::NewWithoutStatus { seq, oid } => (
            "new has a status",
            Some(*seq),
            Some(*oid),
            "no open or triggered status".to_owned(),
        ),
        JoinIssue::RemoveWithoutStatus { seq, oid } => (
            "remove has a status",
            Some(*seq),
            Some(*oid),
            "no terminal status".to_owned(),
        ),
        JoinIssue::TimeReversal {
            seq,
            oid,
            prev_ts,
            ts,
        } => (
            "joined time is monotone",
            Some(*seq),
            Some(*oid),
            format!("ts {ts} after previous {prev_ts}"),
        ),
        JoinIssue::Number { oid, msg } => ("number fits scale", None, Some(*oid), msg.clone()),
        JoinIssue::FillTimeMismatch {
            seq,
            oid,
            trade_ts,
            status_ts,
        } => (
            "fill time equals its filled status time",
            Some(*seq),
            Some(*oid),
            format!("trade at ts {trade_ts}, filled status at ts {status_ts}"),
        ),
        JoinIssue::TradeWithoutFill { index, oid, left } => (
            "every trade has a fill",
            None,
            Some(*oid),
            format!(
                "trade {index} matches no update diff in stream order ({left} trades left over)"
            ),
        ),
    };
    Violation {
        check,
        seq,
        oid,
        detail,
        context: String::new(),
    }
}

fn cross_check(
    e: &Event,
    entry: &HashMap<u64, &StatusRecord>,
    any: &HashMap<u64, &StatusRecord>,
    scale: Scale,
    report: &mut Report,
) -> Result<(), Violation> {
    let fail = |check, detail: String| Violation {
        check,
        seq: Some(e.seq),
        oid: Some(e.oid),
        detail,
        context: String::new(),
    };
    match e.kind {
        EventKind::Add { sz, .. } => {
            let r = entry
                .get(&e.oid)
                .ok_or_else(|| fail("add matches status", "no open or triggered status".into()))?;
            let side = if r.is_ask { Side::Ask } else { Side::Bid };
            if side != e.side {
                return Err(fail(
                    "add matches status",
                    format!("side {:?}, status says {side:?}", e.side),
                ));
            }
            let px = scale
                .oxford_px(r.limit_px)
                .map_err(|err| fail("add matches status", err.to_string()))?;
            if px != e.px {
                return Err(fail(
                    "add matches status",
                    format!("px {}, status says {}", e.px.0, px.0),
                ));
            }
            let st_sz = scale
                .oxford_sz(r.sz)
                .map_err(|err| fail("add matches status", err.to_string()))?;
            // A reduce-only order can rest clipped to the position.
            if r.tif_id == tif_id::ALO && !r.reduce_only && sz != st_sz {
                return Err(fail(
                    "ALO add size equals status size",
                    format!("add {} vs status {}", sz.0, st_sz.0),
                ));
            }
            // A position TP/SL with size 0 closes the whole position: its
            // size is only known when it triggers.
            if r.is_position_tpsl && st_sz.0 == 0 {
                report.adds_position_sized += 1;
                return Ok(());
            }
            if sz > st_sz {
                return Err(fail(
                    "add size within status size",
                    format!("add {} vs status {}", sz.0, st_sz.0),
                ));
            }
            report.adds_partially_filled_on_arrival += usize::from(sz < st_sz);
        }
        EventKind::Remove { reason } => match reason {
            RemoveReason::Fill => report.removes.0 += 1,
            RemoveReason::Cancel | RemoveReason::SystemCancel(_) => report.removes.1 += 1,
            RemoveReason::Unknown => {
                return Err(fail("remove has a status", "reason unknown".into()));
            }
        },
        EventKind::Fill { before, after } | EventKind::Resize { before, after } => {
            if after >= before {
                return Err(fail(
                    "fill reduces size",
                    format!("{} -> {}", before.0, after.0),
                ));
            }
            if matches!(e.kind, EventKind::Fill { .. }) {
                report.fills += 1;
                return Ok(());
            }
            // The join found no trade for this size cut. Only a reduce-only
            // order shrinks without trading (clipped to the position).
            report.resizes += 1;
            match any.get(&e.oid) {
                Some(r) if r.reduce_only => {}
                Some(_) => {
                    return Err(fail(
                        "size cut without a trade is on a reduce-only order",
                        format!(
                            "{} -> {} matches no trade and the order is not reduce-only",
                            before.0, after.0
                        ),
                    ));
                }
                None => report.resizes_unverified += 1,
            }
        }
    }
    Ok(())
}

/// Orders the matching engine skipped and canceled (margin, self-trade,
/// reduce-only), with the `ts` of that cancel. The diff stream lists the
/// cancel after the fills that passed the order by.
fn match_time_cancels(events: &[Event]) -> HashMap<u64, u64> {
    events
        .iter()
        .filter(|e| {
            matches!(
                e.kind,
                EventKind::Remove {
                    reason: RemoveReason::SystemCancel(_)
                }
            )
        })
        .map(|e| (e.oid, e.ts_ns))
        .collect()
}

/// A fill never trades through a better-priced resting order, except one
/// the matching engine skips and cancels in the same block.
fn check_price_priority(
    book: &Book,
    e: &Event,
    skipped: &HashMap<u64, u64>,
) -> Result<(), Violation> {
    if !matches!(e.kind, EventKind::Fill { .. }) {
        return Ok(());
    }
    for (px, level) in book.levels_best_first(e.side) {
        if px == e.px {
            break;
        }
        if level.total == 0 {
            continue;
        }
        let ahead = book
            .level_orders(e.side, px)
            .into_iter()
            .find(|&(o, s)| s.0 > 0 && skipped.get(&o) != Some(&e.ts_ns));
        if let Some((oid, sz)) = ahead {
            return Err(Violation {
                check: "fill respects price priority",
                seq: Some(e.seq),
                oid: Some(e.oid),
                detail: format!(
                    "trade at px {} while oid {oid} rests at the better px {} with size {}",
                    e.px.0, px.0, sz.0
                ),
                context: level_context(book, e),
            });
        }
    }
    Ok(())
}

fn check_group(book: &Book, next_seq: u64) -> Result<(), Violation> {
    let seq = (next_seq != u64::MAX).then_some(next_seq);
    book.check_structure().map_err(|detail| Violation {
        check: "book structure",
        seq,
        oid: None,
        detail,
        context: String::new(),
    })?;
    // A fill to zero and the removal of the filled order are two diffs of
    // one block, so no empty order may be left when the block ends.
    if book.zero_size_orders() > 0 {
        let stale: Vec<_> = [Side::Bid, Side::Ask]
            .into_iter()
            .flat_map(|side| {
                book.levels_best_first(side)
                    .flat_map(move |(px, _)| book.level_orders(side, px))
            })
            .filter(|&(_, sz)| sz.0 == 0)
            .map(|(oid, _)| oid)
            .take(8)
            .collect();
        return Err(Violation {
            check: "no zero-size order rests at a block boundary",
            seq,
            oid: stale.first().copied(),
            detail: format!(
                "orders resting with size zero at the end of the block: {}",
                book.zero_size_orders()
            ),
            context: format!("oids {stale:?}"),
        });
    }
    if let (Some(b), Some(a)) = (book.best_bid(), book.best_ask()) {
        if b >= a {
            return Err(Violation {
                check: "book not crossed at the end of a block",
                seq,
                oid: None,
                detail: format!("best bid {} >= best ask {}", b.0, a.0),
                context: format!(
                    "bid {:?} | ask {:?}",
                    book.level_orders(Side::Bid, b),
                    book.level_orders(Side::Ask, a)
                ),
            });
        }
    }
    Ok(())
}

fn check_alo_coverage(
    joined: &Joined,
    statuses: &[StatusRecord],
    added: &HashSet<u64>,
) -> Result<(), Violation> {
    let adds = joined
        .events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::Add { .. }))
        .map(|e| e.oid);
    let (Some(lo), Some(hi)) = (adds.clone().min(), adds.max()) else {
        return Ok(());
    };
    for r in statuses {
        if r.status_id == status_id::OPEN
            && r.tif_id == tif_id::ALO
            && !r.is_trigger
            && (lo..=hi).contains(&r.oid)
            && !added.contains(&r.oid)
        {
            return Err(Violation {
                check: "every ALO open produces an add",
                seq: None,
                oid: Some(r.oid),
                detail: format!("ALO open at ts {} has no new diff", r.ts),
                context: String::new(),
            });
        }
    }
    Ok(())
}

fn check_no_stale_orders(
    book: &Book,
    seeds: &[crate::oxford::join::SeedOrder],
    events: &[Event],
    terminal_ts: &HashMap<u64, u64>,
    last_ts: u64,
) -> Result<(), Violation> {
    let oids = seeds
        .iter()
        .map(|s| s.oid)
        .chain(events.iter().map(|e| e.oid));
    for oid in oids {
        if book.contains(oid) {
            if let Some(&t) = terminal_ts.get(&oid) {
                if t <= last_ts {
                    return Err(Violation {
                        check: "no order outlives its terminal status",
                        seq: None,
                        oid: Some(oid),
                        detail: format!(
                            "terminal status at ts {t}, still resting at last ts {last_ts}"
                        ),
                        context: String::new(),
                    });
                }
            }
        }
    }
    Ok(())
}

fn level_context(book: &Book, e: &Event) -> String {
    let orders = book.level_orders(e.side, e.px);
    let shown: Vec<_> = orders.iter().take(8).collect();
    format!(
        "{:?} px {}: {} orders {:?}{}",
        e.side,
        e.px.0,
        orders.len(),
        shown,
        if orders.len() > 8 { " ..." } else { "" }
    )
}
