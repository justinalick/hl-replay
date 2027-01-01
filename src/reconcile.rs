//! Replay with reconciliation (DESIGN.md section 6, decision D1).
//!
//! Oxford data has no snapshots, so a replay is checked at two levels, both
//! fatal. Each check has a name, reported in [`Violation::check`].
//!
//! 1. Book invariants after every block: list and level structure, no order
//!    of size zero left resting, best bid below best ask. The structure is
//!    checked at the price levels the block's events touched, and across
//!    the whole book after the first block, every 64th and the last;
//!    [`BookCheck::EveryBlock`] checks the whole book every time.
//! 2. Cross-stream consistency per event, against the order statuses and
//!    the trade file:
//!    - Adds. Every add has an `open` or `triggered` status with its side
//!      and price. Its size is the status size minus what the order took as
//!      the aggressor of its own trades, exactly. A reduce-only order may
//!      rest with less (clipped to the position), and a position TP/SL
//!      order of size zero is not checked. Adds arrive in the order of
//!      their order ids, which the exchange hands out in sequence, so the
//!      queue order of the book is the exchange's (trigger orders, which
//!      join when they activate, are exempt).
//!    - Fills. Every fill is the next trade of the trade file (order, price,
//!      size) and carries its time, and no trade is left over. The time is
//!      confirmed twice more: by the `filled` status of the resting order
//!      when the fill empties it (a resting order has no status for a fill
//!      that leaves it size), and by the status with which the order that
//!      took the trade arrives (`open`, or `triggered` for a trigger
//!      order), which is in the trade's block (a TWAP slice has no
//!      status). A fill takes the first live order of the best
//!      level: nothing rests at a better price or ahead of it in its queue,
//!      except orders the matching engine skips and cancels in the same
//!      block.
//!    - Takers. The trades an order took add up to the size its statuses
//!      report: for an order that rests, the status size minus the add; for
//!      one that never rests, the size it arrived with minus the size left
//!      in its last status. A reduce-only order may take less. An order
//!      with a `filled` status that never rested took a trade.
//!    - Other size cuts. A cut that is not a trade is on a reduce-only
//!      order.
//!    - Removes. Every remove has a terminal status. A cancel removes
//!      exactly the size its status reports. An order removed as filled was
//!      emptied by a trade.
//!    - Coverage. No seeded order has an `open` status in the window after
//!      its first block, every
//!      `open` status of an order that rests has an add, a limit order
//!      placed before the window that ends inside it was on the book,
//!      joined time never goes backwards, and no order outlives its
//!      terminal status.
//!
//! What this cannot see: an order that rests untouched through the whole
//! window, the size of a seeded order before its first event, the last
//! partial fill of an order that is still resting when the data ends, and
//! the size of a reduce-only order until a cancel or a fill pins it. A
//! trade missing from both the diffs and the trade file is caught by the
//! taker's statuses unless the taker is a TWAP slice or a reduce-only
//! order. The time of a trade taken by a TWAP slice that leaves the resting
//! order on the book is the trade file's alone ([`Report::fills`] minus
//! [`Report::fills_time_confirmed`] counts those).
//!
//! `examples/inject_errors.rs` measures these limits: it corrupts one input
//! record per trial and reports which check, if any, notices.
//!
//! Level 3 (snapshot equality) is [`crate::Snapshot::diff`], used wherever a
//! snapshot exists.

use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt;

use crate::book::Book;
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::num::{Px, Scale};
use crate::oidmap::{OidBuildHasher, OidSet};
use crate::oxford::index::StatusIndex;
use crate::oxford::join::{JoinIssue, Joined};
use crate::oxford::status::{StatusRecord, order_type_id, status_id, tif_id};
use crate::oxford::trade::Trade;
use crate::replay::{Replay, ReplayConfig};

/// Every name a [`Violation::check`] can carry. Each has a test with an
/// input that fails it.
pub const CHECKS: [&str; 28] = [
    "new has a status",
    "remove has a status",
    "joined time is monotone",
    "number fits scale",
    "fill time equals its filled status time",
    "every trade has a fill",
    "every fill has a trade",
    "seeded order has no open status in the window",
    "seed insert",
    "add matches status",
    "add size equals status size minus taker trades",
    "add size within status size",
    "adds arrive in oid order",
    "fill reduces size",
    "a trade happens when its taker order arrives",
    "size cut without a trade is on a reduce-only order",
    "fill respects price priority",
    "fill respects time priority",
    "a filled order is emptied by a trade",
    "cancel removes the size its status reports",
    "book operation",
    "book structure",
    "no zero-size order rests at a block boundary",
    "book not crossed at the end of a block",
    "every open that rests produces an add",
    "a taker's trades add up to the size its statuses report",
    "an order that ends in the window was on the book",
    "no order outlives its terminal status",
];

/// Under [`BookCheck::Touched`] the whole book is checked after the first
/// block, after every this many blocks and after the last.
const WHOLE_BOOK_EVERY: usize = 64;

/// How often a reconciling replay checks the structure of its whole book
/// ([`Book::check_structure`]): every order's links and index entry, every
/// level's total and count, and that the levels hold exactly the indexed
/// orders. It is a check of the book code, not of the data, and every other
/// check runs the same under both settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BookCheck {
    /// After each block, the price levels its events touched
    /// ([`Book::check_levels`]), with the book's count of emptied orders;
    /// the whole book after the first block, after every 64th and after
    /// the last.
    ///
    /// An operation on the book changes the level it names, so this finds
    /// what the whole-book check finds, in the same block, with one
    /// exception: a fault in the book code that damages a level no event of
    /// the block named, or leaves an order outside every level, is reported
    /// up to 64 blocks later, and not at all if it is undone before then.
    /// The book a replay ends with is always checked whole.
    #[default]
    Touched,
    /// The whole book after every block. On a busy hour this is the
    /// largest single cost of reconciling: every resting order is visited
    /// once per block.
    EveryBlock,
}

impl BookCheck {
    /// The environment variable that [`Self::from_env`] reads.
    pub const ENV: &'static str = "HYPERGHOST_FULL_BOOK_CHECK";

    /// [`Self::EveryBlock`] when the environment variable
    /// `HYPERGHOST_FULL_BOOK_CHECK` is set to anything but nothing or `0`,
    /// and [`Self::Touched`] otherwise. [`replay_oxford`] and
    /// [`verified_replay`] choose with this, so the variable reaches every
    /// caller: the command line, the Python package and the benches.
    /// [`Report::whole_book_checks`] shows which one ran.
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_var(std::env::var_os(Self::ENV).as_deref())
    }

    fn from_var(value: Option<&std::ffi::OsStr>) -> Self {
        match value {
            Some(v) if !v.is_empty() && v != "0" => Self::EveryBlock,
            _ => Self::Touched,
        }
    }

    /// Whether the whole book is due after a block, `blocks_done` blocks
    /// having been checked before it.
    fn whole_book_due(self, blocks_done: usize) -> bool {
        match self {
            Self::Touched => blocks_done.is_multiple_of(WHOLE_BOOK_EVERY),
            Self::EveryBlock => true,
        }
    }
}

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
    /// Times the structure of the whole book was checked: once per block
    /// under [`BookCheck::EveryBlock`], and after the first block, every
    /// 64th and the last under [`BookCheck::Touched`]. For node data, the
    /// checkpoints compared.
    pub whole_book_checks: usize,
    /// User cancels that are the first half of a modify.
    pub modifies: usize,
    /// Seed orders inserted before the first event.
    pub seeds: usize,
    /// Seeds whose size is only an upper bound.
    pub seeds_size_uncertain: usize,
    /// Seeds with an `open` status in the window's first block: their `new`
    /// diff ended the previous file.
    pub seeds_opened_in_first_block: usize,
    /// Seeds a trade showed to stand ahead of their oid place (see
    /// [`Joined::seeds_moved_ahead`]).
    pub seeds_moved_ahead: usize,
    /// Trades that never touched the book (see [`Joined::trades_off_book`]).
    pub trades_off_book: usize,
    /// Adds of orders that traded as the aggressor before they rested.
    pub adds_partially_filled_on_arrival: usize,
    /// Reduce-only adds that rest with less than the status size minus the
    /// order's taker trades (clipped to the position).
    pub adds_clipped: usize,
    /// Triggered position TP/SL adds whose status size is 0 (whole position).
    pub adds_position_sized: usize,
    /// Triggered orders that rest at a price other than the limit of their
    /// trigger statuses: the price of their first status after the trigger,
    /// or within the 10% slippage of a stop or take-profit market order.
    pub adds_triggered_repriced: usize,
    /// Adds whose status price is all ones (too large for the record), so
    /// the price could not be compared.
    pub adds_px_unrepresentable: usize,
    /// Removes by reason: (fill, cancel).
    pub removes: (usize, usize),
    /// Fill removes of seeded orders whose last trade is before the data,
    /// so the size left could not be checked.
    pub removes_fill_unverified: usize,
    /// GTC orders with an `open` status that traded on arrival and whose
    /// remainder never reached the book. No status says why.
    pub opens_not_rested: usize,
    /// Fills, each matched to its trade.
    pub fills: usize,
    /// Of those, fills whose time a second record confirms: the status
    /// with which the order that took them arrives, or the resting order's
    /// own `filled` status. The rest were taken by TWAP slices, which have
    /// no status, and left the resting order on the book: only the trade
    /// file dates them.
    pub fills_time_confirmed: usize,
    /// Of the fills, those whose taker's trades add up exactly to the size
    /// its statuses report. The rest were taken by TWAP slices or by
    /// reduce-only orders, which may take less than their size.
    pub fills_size_confirmed: usize,
    /// Size cuts that are not trades (reduce-only orders clipped to the
    /// position).
    pub resizes: usize,
    /// Of those, cuts on orders with no status in the window, so the
    /// reduce-only flag could not be checked.
    pub resizes_unverified: usize,
    /// Orders resting at the end.
    pub resting_at_end: usize,
}

/// Status and trade lookups for one reconciliation run.
struct Tables<'a> {
    scale: Scale,
    /// Every order's statuses.
    ix: StatusIndex<'a>,
    /// Size each order took as the aggressor of its trades.
    taken: FxHashMap<u64, u64>,
    /// Orders the matching engine skipped and canceled (margin, self-trade,
    /// reduce-only), with the time of that cancel. The diff stream lists
    /// the cancel after the fills that passed the order by.
    skipped: FxHashMap<u64, u64>,
}

impl<'a> Tables<'a> {
    fn new(joined: &Joined, statuses: &'a [StatusRecord], scale: Scale) -> Self {
        let mut t = Self {
            scale,
            ix: StatusIndex::new(statuses),
            taken: FxHashMap::default(),
            skipped: FxHashMap::default(),
        };
        for trade in &joined.trades {
            *t.taken.entry(trade.taker_oid).or_default() += trade.sz.0;
        }
        for e in &joined.events {
            if let EventKind::Remove {
                reason: RemoveReason::SystemCancel(_),
            } = e.kind
            {
                t.skipped.insert(e.oid, e.ts_ns);
            }
        }
        t
    }

    /// Whether the resting order has a `filled` status for a fill that
    /// leaves it with `left`. Only the fill that empties an order has one:
    /// a `filled` status with size left is the aggressor's own. The join
    /// has already compared the time of that status with the trade's.
    fn has_filled_status(&self, oid: u64, left: u64) -> bool {
        left == 0
            && self
                .ix
                .terminal(oid)
                .is_some_and(|r| r.status_id == status_id::FILLED)
    }
}

/// What the replay has seen so far.
#[derive(Default)]
struct Seen {
    /// Orders with an add.
    added: OidSet,
    /// Orders whose last event is a trade that left them empty.
    emptied: FxHashSet<u64>,
    /// Seeds of unknown size (only a fill removes them) not yet removed.
    uncertain: FxHashSet<u64>,
    /// Fills so far: the next fill is this entry of the joined trades.
    fills: usize,
    /// Oid of the last add of an order that is not a trigger order.
    last_add: u64,
}

/// A replay of a window that passed [`replay_oxford`].
///
/// [`verified_replay`] is the only way to make one, so a simulator built
/// with [`crate::sim::Simulator::verified`] cannot run on data that was
/// never checked. It cannot be built by hand:
///
/// ```compile_fail
/// let r = hyperghost::reconcile::Reconciled { replay: todo!(), report: Default::default() };
/// ```
#[derive(Debug)]
pub struct Reconciled<'a> {
    replay: Replay<'a>,
    report: Report,
    /// Whether the replay starts from every order that was resting (a
    /// node's checkpoint), not only from the older orders its own events
    /// touch (an Oxford window's seed).
    full_start: bool,
}

impl<'a> Reconciled<'a> {
    /// Wrap a replay whose window passed reconciliation and that starts
    /// from every order that was resting (crate only).
    pub(crate) fn new(replay: Replay<'a>, report: Report) -> Self {
        Self {
            replay,
            report,
            full_start: true,
        }
    }

    /// Whether the replay starts from every order that was resting. An
    /// Oxford window does not: its seed holds only the older orders that
    /// its own events touch ([`crate::oxford::join`]).
    pub(crate) fn starts_from_every_resting_order(&self) -> bool {
        self.full_start
    }

    /// The reconciliation counts of the window.
    #[must_use]
    pub fn report(&self) -> &Report {
        &self.report
    }

    /// The replay, not yet started.
    #[must_use]
    pub fn into_replay(self) -> Replay<'a> {
        self.replay
    }
}

/// Reconcile a joined Oxford window, then return a fresh replay of it.
///
/// # Errors
///
/// Returns the first [`Violation`] that [`replay_oxford`] finds, or a
/// `seed` violation if two seeded orders share an oid.
pub fn verified_replay<'a>(
    joined: &'a Joined,
    statuses: &[StatusRecord],
    scale: Scale,
    cfg: ReplayConfig,
) -> Result<Reconciled<'a>, Violation> {
    let (_, report) = replay_oxford(joined, statuses, scale)?;
    let book = joined.seeded_book().map_err(|e| Violation {
        check: "seed",
        seq: None,
        oid: None,
        detail: e.to_string(),
        context: String::new(),
    })?;
    Ok(Reconciled {
        replay: Replay::new(book, &joined.events, cfg),
        report,
        full_start: false,
    })
}

/// Replay joined Oxford events with full reconciliation. The structure of
/// the book is checked as [`BookCheck::from_env`] says: at the levels each
/// block touched, unless `HYPERGHOST_FULL_BOOK_CHECK` asks for the whole
/// book after every block.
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
    replay_oxford_with(joined, statuses, scale, BookCheck::from_env())
}

/// [`replay_oxford`] with the book check named by the caller, whatever the
/// environment says. The book and every count but
/// [`Report::whole_book_checks`] are the same under both.
///
/// # Errors
///
/// Returns the first [`Violation`], as [`replay_oxford`] does.
pub fn replay_oxford_with(
    joined: &Joined,
    statuses: &[StatusRecord],
    scale: Scale,
    check: BookCheck,
) -> Result<(Book, Report), Violation> {
    if let Some(issue) = joined.issues.first() {
        return Err(join_violation(issue));
    }
    let t = Tables::new(joined, statuses, scale);
    let mut book = Book::with_capacity(joined.seeds.len() + 4096, 1024);
    let mut report = Report {
        seeds: joined.seeds.len(),
        modifies: joined.modifies,
        seeds_moved_ahead: joined.seeds_moved_ahead,
        trades_off_book: joined.trades_off_book,
        ..Report::default()
    };
    let mut seen = Seen {
        // Sized for the window's adds, so the set never grows mid-run.
        added: OidSet::with_capacity_and_hasher(joined.events.len() / 2, OidBuildHasher::default()),
        ..Seen::default()
    };
    let first_ts = statuses.iter().map(|r| r.ts).min();
    for s in &joined.seeds {
        let fail = |check, detail| Violation {
            check,
            seq: None,
            oid: Some(s.oid),
            detail,
            context: String::new(),
        };
        // An order placed inside the window has a `new` diff before any
        // other diff, so it is never a seed. The one exception is the
        // window's first block: Oxford cuts its status and diff files at
        // the same moment, but not always between the same two orders of
        // that block, so an order's `open` can start the window while its
        // `new` ended the previous diff file (ETH, 2025-12-12 22:00 UTC).
        if let Some(r) = t.ix.entry(s.oid) {
            if Some(r.ts) == first_ts {
                report.seeds_opened_in_first_block += 1;
            } else {
                return Err(fail(
                    "seeded order has no open status in the window",
                    format!(
                        "placed at ts {}, yet a diff touches it before any new diff",
                        r.ts
                    ),
                ));
            }
        }
        if s.sz_uncertain {
            report.seeds_size_uncertain += 1;
            seen.uncertain.insert(s.oid);
        }
        book.add(s.oid, s.side, s.px, s.sz, None)
            .map_err(|e| fail("seed insert", e.to_string()))?;
    }

    let mut group_ts = None;
    // Class of the previous event, and whether the class has dropped inside
    // the current block.
    let (mut prev_class, mut split) = (Class::ORDER[0], false);
    // The levels the current block's events touch (see `check_group`).
    let mut touched: Vec<(Side, Px)> = Vec::with_capacity(256);
    for e in &joined.events {
        if group_ts.is_some_and(|t| t != e.ts_ns) {
            let whole = check.whole_book_due(report.blocks);
            check_group(&book, e.seq, &mut touched, whole)?;
            report.whole_book_checks += usize::from(whole);
            report.blocks += 1;
            report.blocks_with_several_batches += usize::from(split);
            (prev_class, split) = (Class::ORDER[0], false);
        }
        group_ts = Some(e.ts_ns);
        split |= e.class < prev_class;
        prev_class = e.class;
        cross_check(&book, e, &joined.trades, &t, &mut seen, &mut report)?;
        check_priority(&book, e, &t.skipped)?;
        if touched.last() != Some(&(e.side, e.px)) {
            touched.push((e.side, e.px));
        }
        book.apply(e).map_err(|err| Violation {
            check: "book operation",
            seq: Some(e.seq),
            oid: Some(e.oid),
            detail: err.to_string(),
            context: level_context(&book, e),
        })?;
        match e.kind {
            EventKind::Add { .. } => {
                seen.added.insert(e.oid);
            }
            EventKind::Fill { after, .. } if after.0 == 0 => {
                seen.emptied.insert(e.oid);
            }
            _ => {}
        }
    }
    if group_ts.is_some() {
        check_group(&book, u64::MAX, &mut touched, true)?;
        report.whole_book_checks += 1;
        report.blocks += 1;
        report.blocks_with_several_batches += usize::from(split);
    }

    check_coverage(joined, statuses, &t, &seen.added, &mut report)?;
    check_takers(joined, statuses, &t, &seen.added, &mut report)?;
    check_ended_orders(joined, statuses, &t, &seen.added)?;
    if let Some(last_ts) = group_ts {
        check_no_stale_orders(&book, &joined.seeds, &joined.events, &t.ix, last_ts)?;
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
    book: &Book,
    e: &Event,
    trades: &[Trade],
    t: &Tables,
    seen: &mut Seen,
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
            check_add(e, sz.0, t, seen, report).map_err(|(c, d)| fail(c, d))
        }
        EventKind::Remove { reason } => {
            check_remove(book, e, reason, t, seen, report).map_err(|(c, d)| fail(c, d))
        }
        EventKind::Fill { before, after } | EventKind::Resize { before, after } => {
            if after >= before {
                return Err(fail(
                    "fill reduces size",
                    format!("{} -> {}", before.0, after.0),
                ));
            }
            if matches!(e.kind, EventKind::Fill { .. }) {
                report.fills += 1;
                let trade = trades.get(seen.fills);
                seen.fills += 1;
                return check_fill(e, before.0 - after.0, after.0, trade, t, report)
                    .map_err(|(c, d)| fail(c, d));
            }
            // The join found no trade for this size cut. Only a reduce-only
            // order shrinks without trading (clipped to the position).
            report.resizes += 1;
            match t.ix.first(e.oid) {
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
            Ok(())
        }
    }
}

/// A failed check and its detail.
type Failed = (&'static str, String);

/// A fill against its trade and the time of the taker order. The aggressor of a
/// trade is the order that just arrived, so the status it arrives with
/// (`open`, `triggered` for a trigger order, or its only status for an
/// order that has neither) is in the trade's block. A TWAP slice has no
/// status: the only second record of its trade's time is the resting
/// order's `filled` status, which exists only when the trade empties it.
fn check_fill(
    e: &Event,
    size: u64,
    left: u64,
    trade: Option<&Trade>,
    t: &Tables,
    report: &mut Report,
) -> Result<(), Failed> {
    const CHECK: &str = "a trade happens when its taker order arrives";
    let Some(trade) = trade else {
        return Err((
            "every fill has a trade",
            "the joined trades end before this fill".to_owned(),
        ));
    };
    // Joined is publicly constructible. A trade at the right index
    // still has to account for this exact book change.
    if trade.maker_oid != e.oid
        || trade.ts_ns != e.ts_ns
        || trade.maker_side != e.side
        || trade.px != e.px
        || trade.sz.0 != size
    {
        return Err((
            "every fill has a trade",
            format!("trade {} does not match this fill", report.fills - 1),
        ));
    }
    if trade.taker_twap {
        report.fills_time_confirmed += usize::from(t.has_filled_status(e.oid, left));
        return Ok(());
    }
    let taker = trade.taker_oid;
    let v = t.ix.get(taker);
    match v.entry.or(v.first) {
        Some(r) if r.ts == e.ts_ns => {
            report.fills_time_confirmed += 1;
            Ok(())
        }
        Some(r) => Err((
            CHECK,
            format!(
                "trade at ts {}, taker oid {taker} arrived at ts {}",
                e.ts_ns, r.ts
            ),
        )),
        None => Err((
            CHECK,
            format!("trade at ts {}, taker oid {taker} has no status", e.ts_ns),
        )),
    }
}

/// An add against the status that placed the order.
fn check_add(
    e: &Event,
    sz: u64,
    t: &Tables,
    seen: &mut Seen,
    report: &mut Report,
) -> Result<(), Failed> {
    const STATUS: &str = "add matches status";
    let r =
        t.ix.entry(e.oid)
            .ok_or((STATUS, "no open or triggered status".to_owned()))?;
    // Order ids are handed out in sequence, and an order joins its queue
    // when it is placed. A trigger order joins when it activates.
    if !r.is_trigger {
        if e.oid <= seen.last_add {
            return Err((
                "adds arrive in oid order",
                format!("added after oid {}", seen.last_add),
            ));
        }
        seen.last_add = e.oid;
    }
    let side = if r.is_ask { Side::Ask } else { Side::Bid };
    if side != e.side {
        return Err((STATUS, format!("side {:?}, status says {side:?}", e.side)));
    }
    let px = t
        .scale
        .oxford_px(r.limit_px)
        .map_err(|err| (STATUS, err.to_string()))?;
    if px != e.px {
        if r.limit_px & PX_MANTISSA == PX_MANTISSA {
            // The price does not fit the 29 bits of the record (a stop sent
            // with a limit of 900,000,001): nothing to compare.
            report.adds_px_unrepresentable += 1;
        } else if r.is_trigger && triggered_at(t, r, side, e.px)? {
            report.adds_triggered_repriced += 1;
        } else {
            return Err((STATUS, format!("px {}, status says {}", e.px.0, px.0)));
        }
    }
    let status_sz = t
        .scale
        .oxford_sz(r.sz)
        .map_err(|err| (STATUS, err.to_string()))?
        .0;
    // A position TP/SL with size 0 closes the whole position: its size is
    // only known when it triggers.
    if r.is_position_tpsl && status_sz == 0 {
        report.adds_position_sized += 1;
        return Ok(());
    }
    // What is left to rest once the order has traded as the aggressor.
    let taken = t.taken.get(&e.oid).copied().unwrap_or(0);
    let rest = status_sz.checked_sub(taken);
    let detail = || format!("add {sz}, status {status_sz} minus {taken} taken on arrival");
    if r.reduce_only {
        // A reduce-only order can rest clipped to the position.
        if rest.is_none_or(|rest| sz > rest) {
            return Err(("add size within status size", detail()));
        }
        report.adds_clipped += usize::from(Some(sz) != rest);
    } else if Some(sz) != rest {
        return Err(("add size equals status size minus taker trades", detail()));
    }
    report.adds_partially_filled_on_arrival += usize::from(taken > 0);
    Ok(())
}

/// All ones in the 29-bit value of an Oxford price: the price did not fit.
const PX_MANTISSA: u32 = (1 << 29) - 1;

/// Whether a trigger order rests at `at` once triggered, when that is not
/// the limit price of its trigger statuses. The first status after the
/// trigger carries the price it rests at. Without one, a stop or
/// take-profit market order is sent with a slippage tolerance of 10% from
/// its trigger price (HL docs, TP/SL orders), rounded to a valid price: it
/// rests from the trigger price to 10% through it, with half a percent and
/// a tick of room for the rounding.
fn triggered_at(t: &Tables, r: &StatusRecord, side: Side, at: Px) -> Result<bool, Failed> {
    const STATUS: &str = "add matches status";
    let px = |raw: u32| {
        t.scale
            .oxford_px(raw)
            .map_err(|err| (STATUS, err.to_string()))
    };
    if let Some(a) = t.ix.get(r.oid).after_trigger {
        return Ok(px(a.limit_px)? == at);
    }
    if !matches!(
        r.order_type_id,
        order_type_id::STOP_MARKET | order_type_id::TP_MARKET
    ) {
        return Ok(false);
    }
    let (trigger, at) = (i128::from(px(r.trigger_px)?.0), i128::from(at.0));
    Ok(match side {
        Side::Bid => trigger <= at && at * 1000 <= trigger * 1105 + 1000,
        Side::Ask => at <= trigger && at * 1000 >= trigger * 895 - 1000,
    })
}

/// A remove against the size on the book and the status that ended the
/// order.
fn check_remove(
    book: &Book,
    e: &Event,
    reason: RemoveReason,
    t: &Tables,
    seen: &mut Seen,
    report: &mut Report,
) -> Result<(), Failed> {
    const CHECK: &str = "cancel removes the size its status reports";
    // An order that is not on the book fails as a book operation.
    let left = book.size_of(e.oid).map(|s| s.0);
    match reason {
        RemoveReason::Unknown => Err(("remove has a status", "reason unknown".to_owned())),
        RemoveReason::Fill => {
            report.removes.0 += 1;
            if seen.emptied.remove(&e.oid) || left.is_none() {
                Ok(())
            } else if seen.uncertain.remove(&e.oid) {
                // Its trades are before the data starts.
                report.removes_fill_unverified += 1;
                Ok(())
            } else {
                Err((
                    "a filled order is emptied by a trade",
                    format!(
                        "removed as filled with size {} left and no trade to zero before it",
                        left.unwrap_or(0)
                    ),
                ))
            }
        }
        RemoveReason::Cancel | RemoveReason::SystemCancel(_) => {
            report.removes.1 += 1;
            let (Some(left), Some(r)) = (left, t.ix.terminal(e.oid)) else {
                return Ok(());
            };
            let status_sz = t
                .scale
                .oxford_sz(r.sz)
                .map_err(|err| (CHECK, err.to_string()))?
                .0;
            if left == status_sz {
                Ok(())
            } else {
                Err((
                    CHECK,
                    format!("{left} on the book, status says {status_sz}"),
                ))
            }
        }
    }
}

/// A fill takes the first live order of the best level. Nothing rests at a
/// better price, and nothing is ahead of the filled order in its queue,
/// except orders the matching engine skips and cancels in the same block.
fn check_priority(book: &Book, e: &Event, skipped: &FxHashMap<u64, u64>) -> Result<(), Violation> {
    if !matches!(e.kind, EventKind::Fill { .. }) {
        return Ok(());
    }
    let live = |&(o, s): &(u64, crate::num::Sz)| s.0 > 0 && skipped.get(&o) != Some(&e.ts_ns);
    let fail = |check, detail| Violation {
        check,
        seq: Some(e.seq),
        oid: Some(e.oid),
        detail,
        context: level_context(book, e),
    };
    for (px, level) in book.levels_best_first(e.side) {
        if px == e.px {
            break;
        }
        if level.total == 0 {
            continue;
        }
        if let Some((oid, sz)) = book.level_orders(e.side, px).into_iter().find(live) {
            return Err(fail(
                "fill respects price priority",
                format!(
                    "trade at px {} while oid {oid} rests at the better px {} with size {}",
                    e.px.0, px.0, sz.0
                ),
            ));
        }
    }
    let queue = book.level_orders(e.side, e.px);
    let ahead = queue
        .iter()
        .take_while(|&&(o, _)| o != e.oid)
        .find(|o| live(o));
    if let Some(&(oid, sz)) = ahead {
        return Err(fail(
            "fill respects time priority",
            format!(
                "trade on this order while oid {oid} is ahead of it in the queue with size {}",
                sz.0
            ),
        ));
    }
    Ok(())
}

/// The checks at the end of a block. The book's structure is checked whole
/// when `whole` is set, and otherwise at the levels the block's events
/// touched, which are the only ones a block can have changed.
fn check_group(
    book: &Book,
    next_seq: u64,
    touched: &mut Vec<(Side, Px)>,
    whole: bool,
) -> Result<(), Violation> {
    let seq = (next_seq != u64::MAX).then_some(next_seq);
    let structure = if whole {
        book.check_structure()
    } else {
        // A block often comes back to a level it left: read each once.
        touched.sort_unstable_by_key(|&(side, px)| (side == Side::Ask, px));
        touched.dedup();
        // The block before ended with no emptied order anywhere (the check
        // below), so every one there is now sits at a touched level, and
        // the book's own count must be the count of those.
        book.check_levels(touched).and_then(|emptied| {
            if emptied == book.zero_size_orders() {
                Ok(())
            } else {
                Err(format!(
                    "{emptied} orders have size zero at the levels the block touched, the book \
                     counts {}",
                    book.zero_size_orders()
                ))
            }
        })
    };
    touched.clear();
    structure.map_err(|detail| Violation {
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

/// Every `open` status of an order that rests has an add. The window's
/// first and last orders may have their add outside it, so only oids within
/// the range of the adds are checked.
fn check_coverage(
    joined: &Joined,
    statuses: &[StatusRecord],
    t: &Tables,
    added: &OidSet,
    report: &mut Report,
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
        if r.status_id != status_id::OPEN
            || r.is_trigger
            || !(lo..=hi).contains(&r.oid)
            || added.contains(&r.oid)
        {
            continue;
        }
        let fail = |detail| Violation {
            check: "every open that rests produces an add",
            seq: None,
            oid: Some(r.oid),
            detail,
            context: String::new(),
        };
        match r.tif_id {
            // A post-only order never trades on arrival: it always rests.
            tif_id::ALO => return Err(fail(format!("ALO open at ts {} has no new diff", r.ts))),
            tif_id::GTC => {
                let taken = t.taken.get(&r.oid).copied().unwrap_or(0);
                let ended_on_arrival = t.ix.terminal(r.oid).is_some_and(|x| x.ts == r.ts);
                if taken == 0 && !ended_on_arrival {
                    return Err(fail(format!(
                        "GTC open at ts {} took nothing and has no new diff",
                        r.ts
                    )));
                }
                let status_sz = t.scale.oxford_sz(r.sz).map_or(0, |s| s.0);
                report.opens_not_rested += usize::from(taken < status_sz && !ended_on_arrival);
            }
            // IOC and market orders never rest.
            _ => {}
        }
    }
    Ok(())
}

/// The trades each order took add up to the size its statuses report, and
/// an order whose statuses say it filled without ever resting took a trade.
fn check_takers(
    joined: &Joined,
    statuses: &[StatusRecord],
    t: &Tables,
    added: &OidSet,
    report: &mut Report,
) -> Result<(), Violation> {
    const CHECK: &str = "a taker's trades add up to the size its statuses report";
    if let Some(extra) = joined.trades.get(report.fills) {
        return Err(join_violation(&JoinIssue::TradeWithoutFill {
            index: report.fills,
            oid: extra.maker_oid,
            left: joined.trades.len() - report.fills,
        }));
    }
    let fail = |oid, detail| Violation {
        check: CHECK,
        seq: None,
        oid: Some(oid),
        detail,
        context: String::new(),
    };
    // Whether each taker's size is pinned by its statuses.
    let mut pinned: FxHashMap<u64, bool> = FxHashMap::default();
    for trade in &joined.trades {
        let oid = trade.taker_oid;
        if let Some(&exact) = pinned.get(&oid) {
            report.fills_size_confirmed += usize::from(exact);
            continue;
        }
        let fail = |detail| fail(oid, detail);
        let sz = |x: u32| t.scale.oxford_sz(x).map(|s| s.0);
        let taken = t.taken.get(&oid).copied().unwrap_or(0);
        let statuses = t.ix.get(oid);
        let entry = statuses.entry;
        let exact = if trade.taker_twap {
            // A TWAP slice has no status.
            false
        } else if added.contains(&oid) {
            // The add is the status size minus what the order took, which
            // the add itself is checked against.
            entry.is_some_and(|r| !r.reduce_only)
        } else {
            // The order never rests: it took what it arrived with, less
            // what its last status says was left.
            let Some(last) = statuses.last else {
                return Err(fail("the order has no status".to_owned()));
            };
            let arrived = entry.map_or(last.orig_sz, |r| r.sz);
            let (Ok(arrived), Ok(left)) = (sz(arrived), sz(last.sz)) else {
                return Err(fail("a status size does not fit the scale".to_owned()));
            };
            let want = arrived.checked_sub(left);
            let reduce_only = entry.is_some_and(|r| r.reduce_only);
            let ok = if entry.is_some_and(|r| r.is_position_tpsl) && arrived == 0 {
                // A position TP/SL closes the whole position, whatever its
                // size is when it triggers.
                true
            } else if reduce_only {
                // Clipped to the position: it may take less.
                want.is_some_and(|w| taken <= w)
            } else {
                want == Some(taken)
            };
            if !ok {
                return Err(fail(format!(
                    "took {taken} in the trade file, statuses say it arrived with {arrived} and {left} was left"
                )));
            }
            !reduce_only
        };
        pinned.insert(oid, exact);
        report.fills_size_confirmed += usize::from(exact);
    }
    // A `filled` status belongs to a resting order or to an order that took
    // a trade. An order that never rested and has no trade lost its trades.
    let seeded: FxHashSet<u64> = joined.seeds.iter().map(|s| s.oid).collect();
    for r in statuses {
        if r.status_id == status_id::FILLED
            && !t.taken.contains_key(&r.oid)
            && !added.contains(&r.oid)
            && !seeded.contains(&r.oid)
        {
            return Err(fail(
                r.oid,
                format!(
                    "filled status at ts {}, yet the order never rested and took no trade",
                    r.ts
                ),
            ));
        }
    }
    Ok(())
}

/// A limit order placed before the window that ends inside it was resting
/// when the window started, so a diff must have touched it. Orders that
/// never rest have such statuses with no diff: IOC and market orders, and
/// trigger orders that never activated.
fn check_ended_orders(
    joined: &Joined,
    statuses: &[StatusRecord],
    t: &Tables,
    added: &OidSet,
) -> Result<(), Violation> {
    let seeded: FxHashSet<u64> = joined.seeds.iter().map(|s| s.oid).collect();
    for r in statuses {
        let rests = matches!(r.tif_id, tif_id::ALO | tif_id::GTC) && !r.is_trigger;
        if !rests
            || !r.is_terminal()
            || t.ix.entry(r.oid).is_some()
            || seeded.contains(&r.oid)
            || added.contains(&r.oid)
        {
            continue;
        }
        return Err(Violation {
            check: "an order that ends in the window was on the book",
            seq: None,
            oid: Some(r.oid),
            detail: format!(
                "status {} at ts {}, placed before the window, and no diff touches the order",
                r.status_id, r.ts
            ),
            context: String::new(),
        });
    }
    Ok(())
}

fn check_no_stale_orders(
    book: &Book,
    seeds: &[crate::oxford::join::SeedOrder],
    events: &[Event],
    statuses: &StatusIndex,
    last_ts: u64,
) -> Result<(), Violation> {
    let oids = seeds
        .iter()
        .map(|s| s.oid)
        .chain(events.iter().map(|e| e.oid));
    for oid in oids {
        if book.contains(oid) {
            if let Some(t) = statuses.terminal(oid).map(|r| r.ts) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::num::{Px, Sz};
    use crate::oxford::testkit::{Case, PX, SCALE, SZ, enc_px, enc_sz};
    use crate::oxford::{DiffKind, RawDiff};

    const BID: Side = Side::Bid;
    const ASK: Side = Side::Ask;
    const ALO: u8 = tif_id::ALO;
    const GTC: u8 = tif_id::GTC;
    const OPEN: u8 = status_id::OPEN;
    const CANCELED: u8 = status_id::CANCELED;
    const FILLED: u8 = status_id::FILLED;
    const SELF_TRADE_CANCELED: u8 = 12;

    /// A small stream that reconciles. Prices are in tenths: `PX` is 100.0.
    fn valid() -> Case {
        let mut c = Case::default();
        // Block 10. An order from before the data is canceled, then three
        // bids and an ask rest.
        c.seed(5, BID, PX - 20, SZ);
        c.remove(10, 9, 5, CANCELED);
        c.add(10, 1, 10, BID, ALO); // 100.0, first in its queue
        c.add(10, 1, 20, BID, ALO); // 100.0, behind order 10
        c.add_at(10, 1, 30, BID, ALO, (PX - 10, SZ)); // 99.0
        c.add_at(10, 2, 40, ASK, ALO, (PX + 10, SZ)); // 101.0
        // Block 20. Sell order 50 takes order 10 whole and 2 of order 20.
        c.taker(20, 3, 50, 7);
        c.fill(20, 10, 5, 50);
        c.fill(20, 20, 2, 50);
        c.remove(20, 1, 10, FILLED);
        // Block 30. Order 20 is canceled with 3 left.
        c.remove(30, 1, 20, CANCELED);
        // Block 40. GTC buy order 60 for 8 takes the ask whole and rests 3.
        c.fill(40, 40, 5, 60);
        c.remove(40, 2, 40, FILLED);
        c.add_at(40, 4, 60, BID, GTC, (PX + 10, 3));
        c.status_mut(60, OPEN).sz = enc_sz(8);
        // Block 50. A new ask, and order 30 is canceled.
        c.add_at(50, 2, 70, ASK, ALO, (PX + 20, SZ));
        c.remove(50, 1, 30, CANCELED);
        c
    }

    fn reconcile(c: &Case) -> Result<(Book, Report), Violation> {
        replay_oxford(&c.join(), &c.statuses, SCALE)
    }

    /// The check that `corrupt` trips on an otherwise valid stream.
    fn failing(corrupt: impl FnOnce(&mut Case)) -> &'static str {
        let mut c = valid();
        corrupt(&mut c);
        let err = reconcile(&c).expect_err("the corrupted stream must not reconcile");
        println!("{err}\n");
        err.check
    }

    fn new_of(c: &Case, oid: u64) -> usize {
        c.diff_at(oid, |k| matches!(k, DiffKind::New { .. }))
    }

    fn remove_of(c: &Case, oid: u64) -> usize {
        c.diff_at(oid, |k| matches!(k, DiffKind::Remove))
    }

    /// Insert a size cut of order 30 right after its add.
    fn cut_30(c: &mut Case, to: u64) {
        let i = new_of(c, 30);
        let (orig, new) = (Sz(SZ), Sz(to));
        let kind = DiffKind::Update { orig, new };
        c.diffs.insert(i + 1, RawDiff { kind, ..c.diffs[i] });
    }

    /// Move order `oid` to price `px`, in its add and its `open` status.
    fn reprice(c: &mut Case, oid: u64, px: i64) {
        let i = new_of(c, oid);
        c.diffs[i].px = Px(px);
        c.status_mut(oid, OPEN).limit_px = enc_px(px);
    }

    /// A triggered stop or take-profit market order rests at up to 10%
    /// through its trigger price, whatever its limit (BTC, 2025-12-02 10:35
    /// UTC: a stop at 50,728.0 rested as a bid at 55,800.0). Any other
    /// order, or any price further away, fails the check.
    #[test]
    fn a_triggered_market_order_may_rest_within_its_slippage() {
        const STATUS: &str = "add matches status";
        let trigger = |c: &mut Case, kind: u8, side: Side, rests_at: i64, trigger_px: i64| {
            c.activate(60, 5, 80, side);
            c.diffs.last_mut().unwrap().px = Px(rests_at);
            let r = c.status_mut(80, status_id::TRIGGERED);
            r.order_type_id = kind;
            (r.limit_px, r.trigger_px) = (enc_px(rests_at - 500), enc_px(trigger_px));
        };
        for kind in [order_type_id::STOP_MARKET, order_type_id::TP_MARKET] {
            for (side, rests_at, ok, bad) in [
                (BID, PX, [905, PX], [904, PX + 1]),
                (ASK, 1170, [1170, 1308], [1169, 1309]),
            ] {
                for trigger_px in ok {
                    let mut c = valid();
                    trigger(&mut c, kind, side, rests_at, trigger_px);
                    let (_, r) = reconcile(&c).unwrap_or_else(|v| panic!("{v}"));
                    assert_eq!(r.adds_triggered_repriced, 1);
                }
                for trigger_px in bad {
                    assert_eq!(
                        failing(|c| trigger(c, kind, side, rests_at, trigger_px)),
                        STATUS
                    );
                }
            }
        }
        for kind in [0, 5] {
            assert_eq!(failing(|c| trigger(c, kind, BID, PX, PX)), STATUS);
        }
    }

    /// Once it triggers, an order's statuses carry the price it rests at:
    /// that price decides, for any order type (BTC, 2025-12-30 09:00 UTC: a
    /// stop with a limit of 90,000.0 rested at 90,001.0, and its cancel
    /// says 90,001.0).
    #[test]
    fn a_triggered_order_rests_at_the_price_of_its_next_status() {
        const STATUS: &str = "add matches status";
        let trigger = |c: &mut Case, after: i64| {
            c.activate(60, 5, 80, BID);
            c.status_mut(80, status_id::TRIGGERED).limit_px = enc_px(PX + 5);
            c.remove(70, 5, 80, status_id::CANCELED);
            let r = c.status_mut(80, status_id::CANCELED);
            (r.triggered, r.limit_px) = (true, enc_px(after));
        };
        let mut c = valid();
        trigger(&mut c, PX);
        let (_, r) = reconcile(&c).unwrap_or_else(|v| panic!("{v}"));
        assert_eq!(r.adds_triggered_repriced, 1);
        assert_eq!(failing(|c| trigger(c, PX - 1)), STATUS);
    }

    /// A price too large for the 29 bits of a status record is stored as
    /// all ones (BTC, 2025-12-12 10:00 UTC: a stop resting at 900,000,001.0).
    /// It cannot be compared, and is counted.
    #[test]
    fn a_status_price_too_large_to_record_is_not_compared() {
        let mut c = valid();
        c.add_at(60, 5, 80, ASK, ALO, (PX + 30, SZ));
        c.status_mut(80, OPEN).limit_px = PX_MANTISSA;
        let (_, r) = reconcile(&c).unwrap_or_else(|v| panic!("{v}"));
        assert_eq!(r.adds_px_unrepresentable, 1);
        // A price written with no decimals (99 is 99.0) is compared.
        let wrong = |c: &mut Case| {
            c.add_at(60, 5, 80, ASK, ALO, (PX + 30, SZ));
            c.status_mut(80, OPEN).limit_px = 99;
        };
        assert_eq!(failing(wrong), "add matches status");
    }

    /// An order whose `open` starts the window but whose `new` diff ended
    /// the previous file is a seed (ETH, 2025-12-12 22:00 UTC, oid
    /// 267525546827). Placed in any later block, it is a gap.
    #[test]
    fn a_seed_may_open_in_the_first_block_only() {
        let seed_opened_at = |c: &mut Case, ts: u64| {
            c.seed(7, BID, PX - 30, SZ);
            c.status(ts, 6, OPEN, 7);
            c.statuses.sort_by_key(|r| r.ts);
            c.remove(60, 6, 7, CANCELED);
        };
        let mut c = valid();
        seed_opened_at(&mut c, 10);
        let (_, r) = reconcile(&c).unwrap_or_else(|v| panic!("{v}"));
        assert_eq!(r.seeds_opened_in_first_block, 1);
        let check = failing(|c| seed_opened_at(c, 20));
        assert_eq!(check, "seeded order has no open status in the window");
    }

    #[test]
    fn the_valid_stream_reconciles() {
        let (book, r) = reconcile(&valid()).unwrap_or_else(|v| panic!("{v}"));
        assert_eq!((r.events, r.blocks, r.seeds), (14, 5, 1));
        assert_eq!((r.fills, r.resizes, r.removes), (3, 0, (2, 3)));
        assert_eq!((r.fills_time_confirmed, r.fills_size_confirmed), (3, 3));
        assert_eq!(r.adds_partially_filled_on_arrival, 1);
        assert_eq!((r.adds_clipped, r.opens_not_rested), (0, 0));
        assert_eq!(r.resting_at_end, 2);
        assert_eq!(
            (book.best_bid(), book.best_ask()),
            (Some(Px(PX + 10)), Some(Px(PX + 20)))
        );
    }

    /// One corrupted input per check, each failing with that check's name.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn every_check_has_an_input_that_fails_it() {
        let mut tripped = vec![
            // The join's own findings.
            failing(|c| c.statuses.retain(|r| !(r.oid == 30 && r.status_id == OPEN))),
            failing(|c| {
                c.statuses
                    .retain(|r| !(r.oid == 30 && r.status_id == CANCELED));
            }),
            failing(|c| c.status_mut(30, OPEN).ts = 5),
            // A seed whose status size has more decimals than a lot.
            failing(|c| c.status_mut(5, CANCELED).sz = (7 << 29) | 1),
            failing(|c| c.status_mut(10, FILLED).ts = 21),
            failing(|c| c.trades.push(c.trades[0])),
            // Seeds: order 30, opened in block 10, the window's first, may
            // be a seed; opened in block 20, it may not.
            failing(|c| {
                let i = new_of(c, 30);
                c.diffs.remove(i);
                c.status_mut(30, OPEN).ts = 20;
                c.statuses.sort_by_key(|r| r.ts);
            }),
            // Adds.
            failing(|c| {
                let i = new_of(c, 30);
                c.diffs[i].side = ASK;
            }),
            failing(|c| {
                let i = new_of(c, 30);
                c.diffs[i].kind = DiffKind::New {
                    sz: Sz(2),
                    insert_before: None,
                };
            }),
            failing(|c| {
                let i = new_of(c, 30);
                c.diffs[i].kind = DiffKind::New {
                    sz: Sz(SZ + 1),
                    insert_before: None,
                };
                c.status_mut(30, OPEN).reduce_only = true;
            }),
            // Order 20 joins the queue ahead of order 10.
            failing(|c| {
                let i = new_of(c, 10);
                c.diffs.swap(i, i + 1);
            }),
            // Size cuts.
            failing(|c| cut_30(c, SZ + 1)),
            failing(|c| cut_30(c, SZ - 1)),
            // Fills. Order 30 moves to 100.5, a better bid than the one that
            // trades. Then: the trades hit order 20 before order 10.
            failing(|c| reprice(c, 30, PX + 5)),
            failing(|c| {
                let i = c.diff_at(10, |k| matches!(k, DiffKind::Update { .. }));
                c.diffs.swap(i, i + 1);
                c.trades.swap(0, 1);
            }),
            // The taker of the block 20 trades arrived a block earlier.
            failing(|c| c.status_mut(50, OPEN).ts = 19),
            // Removes. Order 20, canceled with 3 left, is reported filled,
            // then reported canceled with another size.
            failing(|c| {
                let r = c.status_mut(20, CANCELED);
                (r.status_id, r.sz) = (FILLED, enc_sz(0));
            }),
            failing(|c| c.status_mut(20, CANCELED).sz = enc_sz(SZ)),
            // The book. A fill of order 20 that starts from a size the
            // order does not have, order 10 never removed after its fill,
            // and an ask at the best bid.
            failing(|c| {
                let i = c.diff_at(20, |k| matches!(k, DiffKind::Update { .. }));
                let (orig, new) = (Sz(SZ - 1), Sz(SZ - 3));
                c.diffs[i].kind = DiffKind::Update { orig, new };
            }),
            failing(|c| {
                let i = remove_of(c, 10);
                c.diffs.remove(i);
            }),
            failing(|c| reprice(c, 70, PX + 10)),
            // Coverage. An order that was opened and never added, a taker
            // whose statuses say it took 8 when its trades add up to 7, an
            // order from before the data whose cancel has no diff, and an
            // order that is canceled and never removed.
            failing(|c| {
                c.status(10, 1, OPEN, 35);
            }),
            failing(|c| c.status_mut(50, OPEN).sz = enc_sz(8)),
            failing(|c| {
                let i = remove_of(c, 5);
                c.diffs.remove(i);
            }),
            failing(|c| {
                let i = remove_of(c, 30);
                c.diffs.remove(i);
            }),
        ];

        // Three checks guard against inputs the join never produces.
        let c = valid();
        let mut j = c.join();
        j.seeds.push(j.seeds[0]);
        tripped.push(replay_oxford(&j, &c.statuses, SCALE).unwrap_err().check);
        let mut j = c.join();
        j.trades.pop();
        tripped.push(replay_oxford(&j, &c.statuses, SCALE).unwrap_err().check);
        let mut book = Book::default();
        book.corrupt_for_test();
        tripped.push(
            check_group(&book, 0, &mut Vec::new(), true)
                .unwrap_err()
                .check,
        );

        let mut want = CHECKS.to_vec();
        want.sort_unstable();
        tripped.sort_unstable();
        assert_eq!(tripped, want);
    }

    #[test]
    fn a_joined_trade_must_still_match_its_fill() {
        let c = valid();
        let mut j = c.join();
        let first = j.trades[0];
        for trade in [
            Trade {
                maker_side: ASK,
                ..first
            },
            Trade {
                maker_oid: 20,
                ..first
            },
            Trade { ts_ns: 21, ..first },
            Trade {
                px: Px(PX + 1),
                ..first
            },
            Trade {
                sz: Sz(SZ - 1),
                ..first
            },
        ] {
            j.trades[0] = trade;
            let err = replay_oxford(&j, &c.statuses, SCALE).unwrap_err();
            assert_eq!((err.check, err.oid), ("every fill has a trade", Some(10)));
        }
    }

    #[test]
    fn a_trailing_twap_trade_still_needs_a_fill() {
        let c = valid();
        let mut j = c.join();
        let mut extra = j.trades[0];
        extra.taker_oid = 99;
        extra.taker_twap = true;
        j.trades.push(extra);
        let err = replay_oxford(&j, &c.statuses, SCALE).unwrap_err();
        assert_eq!((err.check, err.oid), ("every trade has a fill", Some(10)));
    }

    #[test]
    fn a_remove_without_a_reason_fails() {
        let c = valid();
        let mut j = c.join();
        let e = j.events.last_mut().unwrap();
        e.kind = EventKind::Remove {
            reason: RemoveReason::Unknown,
        };
        let err = replay_oxford(&j, &c.statuses, SCALE).unwrap_err();
        assert_eq!((err.check, err.oid), ("remove has a status", Some(30)));
    }

    /// A GTC order's add is its status size minus what it took, to the lot.
    #[test]
    fn the_rest_of_a_taker_order_is_checked_exactly() {
        for (rests, ok) in [(3, true), (2, false), (4, false), (8, false)] {
            let mut c = valid();
            let i = new_of(&c, 60);
            c.diffs[i].kind = DiffKind::New {
                sz: Sz(rests),
                insert_before: None,
            };
            let got = reconcile(&c).map(|_| ()).map_err(|v| v.check);
            let want = "add size equals status size minus taker trades";
            assert_eq!(got, if ok { Ok(()) } else { Err(want) }, "rests {rests}");
        }
    }

    #[test]
    fn a_reduce_only_order_may_rest_clipped() {
        let mut c = valid();
        let i = new_of(&c, 30);
        c.diffs[i].kind = DiffKind::New {
            sz: Sz(SZ - 1),
            insert_before: None,
        };
        c.status_mut(30, OPEN).reduce_only = true;
        c.status_mut(30, CANCELED).sz = enc_sz(SZ - 1);
        let (_, r) = reconcile(&c).unwrap_or_else(|v| panic!("{v}"));
        assert_eq!(r.adds_clipped, 1);
    }

    /// The matching engine passes an order it is about to cancel, so a
    /// trade behind it or at a worse price is not a priority violation, as
    /// long as that cancel is in the same block.
    #[test]
    fn an_order_the_engine_skips_does_not_break_priority() {
        let skipped_first = |c: &mut Case| {
            let i = c.diff_at(10, |k| matches!(k, DiffKind::Update { .. }));
            c.diffs.swap(i, i + 1);
            c.trades.swap(0, 1);
        };
        // Order 10 is skipped and canceled in the block of the trades.
        let mut c = valid();
        c.diffs
            .remove(c.diff_at(10, |k| matches!(k, DiffKind::Update { .. })));
        c.trades.remove(0);
        let r = c.status_mut(10, FILLED);
        (r.status_id, r.sz) = (SELF_TRADE_CANCELED, enc_sz(SZ));
        c.status_mut(50, OPEN).sz = enc_sz(2); // the taker trades 2, not 7
        reconcile(&c).unwrap_or_else(|v| panic!("{v}"));
        // The same cancel one block later does not excuse the trade.
        c.status_mut(10, SELF_TRADE_CANCELED).ts = 30;
        let i = remove_of(&c, 10);
        let d = c.diffs.remove(i);
        let at = remove_of(&c, 20);
        c.diffs.insert(at, d);
        assert_eq!(
            reconcile(&c).unwrap_err().check,
            "fill respects time priority"
        );
        // Without any cancel, swapped trades fail too.
        assert_eq!(failing(skipped_first), "fill respects time priority");
    }

    /// A GTC order with an `open` status and no add is fine when it traded
    /// on arrival or ended on arrival, and a failure when it did neither.
    #[test]
    fn an_open_without_an_add_needs_a_reason() {
        let check = |c: &Case| {
            reconcile(c)
                .map(|(_, r)| r.opens_not_rested)
                .map_err(|v| v.check)
        };
        let gtc_open = |c: &mut Case, sz| {
            let r = c.status(20, 4, OPEN, 65);
            (r.tif_id, r.sz) = (GTC, enc_sz(sz));
        };
        // Took nothing, never rested, no terminal status.
        let mut c = valid();
        gtc_open(&mut c, 4);
        assert_eq!(check(&c), Err("every open that rests produces an add"));
        // Rejected or canceled on arrival.
        let mut ended = valid();
        gtc_open(&mut ended, 4);
        ended.status(20, 4, SELF_TRADE_CANCELED, 65);
        assert_eq!(check(&ended), Ok(0));
        // Took part of its size; the rest never reached the book. The data
        // has such orders and no status that explains them, so they are
        // counted. Here order 65 takes the block 20 trades (7) in place of
        // order 50, and its last status reports 2 left of 9.
        let mut c = valid();
        c.statuses.retain(|r| r.oid != 50);
        for t in &mut c.trades[..2] {
            t.taker_oid = 65;
        }
        gtc_open(&mut c, 9);
        c.status(20, 4, FILLED, 65).sz = enc_sz(2);
        assert_eq!(check(&c), Ok(1));
        // Filled whole on arrival: nothing to rest.
        c.status_mut(65, OPEN).sz = enc_sz(7);
        c.status_mut(65, FILLED).sz = enc_sz(0);
        assert_eq!(check(&c), Ok(0));
        // The same when its `filled` status comes a block later: an order
        // that took its whole size has no rest to account for.
        c.status_mut(65, FILLED).ts = 30;
        assert_eq!(check(&c), Ok(0));
    }

    /// An `open` status with no add is not a gap when the order is a
    /// trigger order, which joins the book when it activates, or when its
    /// id is outside the range of the adds: its add is before or after the
    /// data.
    #[test]
    fn an_open_of_a_trigger_order_or_outside_the_adds_needs_no_add() {
        let mut c = valid();
        c.status(20, 4, OPEN, 35).is_trigger = true;
        c.status(50, 4, OPEN, 75);
        reconcile(&c).unwrap_or_else(|v| panic!("{v}"));
    }

    /// A position TP/SL carries size 0 in its statuses: it closes whatever
    /// the position is when it triggers. Only that case is exempt from the
    /// size checks, as a resting order and as a taker.
    #[test]
    fn only_a_position_tpsl_of_size_zero_skips_the_size_checks() {
        const REST: &str = "add size equals status size minus taker trades";
        const TAKE: &str = "a taker's trades add up to the size its statuses report";
        let tpsl = |c: &mut Case, oid: u64, sz: u64| {
            let r = c.status_mut(oid, OPEN);
            (r.is_position_tpsl, r.sz) = (true, enc_sz(sz));
        };
        // Order 30 rests 5 with a status size of 0.
        let mut c = valid();
        tpsl(&mut c, 30, 0);
        let (_, r) = reconcile(&c).unwrap_or_else(|v| panic!("{v}"));
        assert_eq!(r.adds_position_sized, 1);
        // With a size in its status it is checked like any other order,
        // and an order that is not a position TP/SL has no exemption.
        assert_eq!(failing(|c| tpsl(c, 30, SZ - 1)), REST);
        assert_eq!(failing(|c| c.status_mut(30, OPEN).sz = enc_sz(0)), REST);
        // Order 50 takes 7 with a status size of 0.
        let mut c = valid();
        tpsl(&mut c, 50, 0);
        reconcile(&c).unwrap_or_else(|v| panic!("{v}"));
        assert_eq!(failing(|c| tpsl(c, 50, 8)), TAKE);
        assert_eq!(failing(|c| c.status_mut(50, OPEN).sz = enc_sz(0)), TAKE);
    }

    /// A block whose classes drop is replayed as several batches. The
    /// report counts each such block once, the last block included.
    #[test]
    fn a_block_whose_classes_drop_is_counted() {
        let count = |c: &Case| {
            let (_, r) = reconcile(c).unwrap_or_else(|v| panic!("{v}"));
            (r.blocks, r.blocks_with_several_batches)
        };
        // Block 10 opens with one user's cancel, then another's post-only
        // orders. No other block of the valid stream drops.
        let mut c = valid();
        assert_eq!(count(&c), (5, 1));
        // Block 60, the last: a cancel, then another user's post-only order.
        c.remove(60, 2, 70, CANCELED);
        c.add_at(60, 5, 80, BID, ALO, (PX - 30, SZ));
        assert_eq!(count(&c), (6, 2));
    }

    /// An order from before the data whose trades are before the data too.
    /// Its size is a guess, and its removal as filled cannot be checked
    /// against a trade. Both are counted, not failed.
    #[test]
    fn a_seed_filled_before_the_data_is_counted_as_unverified() {
        let mut c = valid();
        let r = c.status_mut(5, CANCELED);
        (r.status_id, r.sz) = (FILLED, enc_sz(0));
        let (_, r) = reconcile(&c).unwrap_or_else(|v| panic!("{v}"));
        assert_eq!((r.seeds_size_uncertain, r.removes_fill_unverified), (1, 1));
        assert_eq!(r.removes, (3, 2));
    }

    /// A size cut on an order with no status in the window: whether the
    /// order is reduce-only cannot be checked, so the cut is counted.
    #[test]
    fn a_size_cut_on_an_order_without_a_status_is_counted() {
        let mut c = valid();
        c.seed(6, ASK, PX + 30, SZ);
        c.cut(6, SZ - 2);
        let (_, r) = reconcile(&c).unwrap_or_else(|v| panic!("{v}"));
        assert_eq!((r.seeds, r.resizes, r.resizes_unverified), (2, 1, 1));
    }

    /// The message names the check, the event, the order and the queue the
    /// event touches. A structure failure found after the last event names
    /// no event.
    #[test]
    fn a_violation_says_where_it_happened() {
        let mut c = valid();
        // The fill of order 20 starts from a size the order does not have.
        let i = c.diff_at(20, |k| matches!(k, DiffKind::Update { .. }));
        let (orig, new) = (Sz(SZ - 1), Sz(SZ - 3));
        c.diffs[i].kind = DiffKind::Update { orig, new };
        let err = reconcile(&c).unwrap_err();
        assert_eq!(
            err.to_string(),
            "reconciliation failed: book operation at event 6, oid 20\n  \
             oid 20: fill 4 -> 2 but tracked size is 5\n  \
             level: Bid px 1000: 2 orders [(10, Sz(0)), (20, Sz(5))]"
        );

        let mut book = Book::default();
        book.corrupt_for_test();
        let full = |seq| check_group(&book, seq, &mut Vec::new(), true).unwrap_err();
        assert_eq!(full(7).seq, Some(7));
        assert_eq!(full(u64::MAX).seq, None);
    }

    /// `HYPERGHOST_FULL_BOOK_CHECK` asks for the whole book after every
    /// block when it is set to anything but nothing or `0`.
    #[test]
    fn the_environment_names_the_book_check() {
        let named = |v: Option<&str>| BookCheck::from_var(v.map(std::ffi::OsStr::new));
        assert_eq!(BookCheck::default(), BookCheck::Touched);
        for off in [None, Some(""), Some("0")] {
            assert_eq!(named(off), BookCheck::Touched, "{off:?}");
        }
        for on in ["1", "true", "yes"] {
            assert_eq!(named(Some(on)), BookCheck::EveryBlock, "{on}");
        }
    }

    /// The lighter check reads the whole book after the first block and
    /// after every 64th. The last block is checked whole wherever it falls.
    #[test]
    fn the_whole_book_is_due_after_the_first_block_and_every_64th() {
        let due = |check: BookCheck| -> Vec<usize> {
            (0..200)
                .filter(|&done| check.whole_book_due(done))
                .collect()
        };
        assert_eq!(due(BookCheck::Touched), [0, 64, 128, 192]);
        assert_eq!(due(BookCheck::EveryBlock), (0..200).collect::<Vec<_>>());
    }

    /// Both book checks pass the same stream and leave the same book and
    /// the same counts; only the number of whole-book checks differs. The
    /// stream has five blocks: the lighter check reads the whole book after
    /// the first and after the last.
    #[test]
    fn both_book_checks_agree() {
        let c = valid();
        let run = |check| replay_oxford_with(&c.join(), &c.statuses, SCALE, check).unwrap();
        let (light_book, light) = run(BookCheck::Touched);
        let (whole_book, whole) = run(BookCheck::EveryBlock);
        assert_eq!(light_book.snapshot(), whole_book.snapshot());
        assert_eq!((light.blocks, light.whole_book_checks), (5, 2));
        assert_eq!((whole.blocks, whole.whole_book_checks), (5, 5));
        let rest = |r: Report| Report {
            whole_book_checks: 0,
            ..r
        };
        assert_eq!(rest(light), rest(whole));
    }

    /// What the lighter check finds in the block where it happens, and the
    /// one thing it leaves to the next whole-book check.
    #[test]
    fn the_lighter_check_reads_the_touched_levels_and_the_count_of_emptied_orders() {
        const EMPTY: &str = "no zero-size order rests at a block boundary";
        let (bid, ask) = ((BID, Px(PX)), (ASK, Px(PX + 10)));
        let fresh = || {
            let mut book = Book::default();
            book.add(1, BID, bid.1, Sz(SZ), None).unwrap();
            book.add(2, ASK, ask.1, Sz(SZ), None).unwrap();
            book
        };
        let light = |book: &Book, at: &[(Side, Px)]| check_group(book, 0, &mut at.to_vec(), false);
        let whole = |book: &Book| check_group(book, 0, &mut Vec::new(), true);

        // A level the block came back to is read once, and a level that is
        // gone has nothing to read.
        let book = fresh();
        light(&book, &[bid, ask, bid, (ASK, Px(PX + 99))]).unwrap();

        // An order emptied by a trade and not removed fails the same check
        // under both.
        let mut book = fresh();
        book.fill(1, Sz(SZ), Sz(0)).unwrap();
        assert_eq!(light(&book, &[bid]).unwrap_err().check, EMPTY);
        assert_eq!(whole(&book).unwrap_err().check, EMPTY);

        // The book's count of emptied orders is wrong: found in the same
        // block, whichever level the block touched.
        let mut book = fresh();
        book.corrupt_for_test();
        let err = light(&book, &[ask]).unwrap_err();
        assert_eq!(err.check, "book structure");
        assert!(err.detail.ends_with("the book counts 1"), "{}", err.detail);

        // A level's total is wrong. The lighter check finds it when the
        // block touched that level. When it did not, the fault waits for
        // the next whole-book check.
        let mut book = fresh();
        book.corrupt_level_for_test(BID, bid.1);
        assert_eq!(light(&book, &[bid]).unwrap_err().check, "book structure");
        light(&book, &[ask]).unwrap();
        assert_eq!(whole(&book).unwrap_err().check, "book structure");
    }

    /// The trade file and the statuses must agree on what each order took,
    /// so a trade missing from the diffs and the trade file alike fails.
    #[test]
    fn a_trade_dropped_from_both_files_fails_at_its_taker() {
        const CHECK: &str = "a taker's trades add up to the size its statuses report";
        // The second trade of taker 50 (2 against order 20), dropped with
        // its diff. Order 20 is then canceled with 5 left, as its status
        // would say had the trade never happened.
        let mut c = valid();
        let i = c.diff_at(20, |k| matches!(k, DiffKind::Update { .. }));
        c.diffs.remove(i);
        c.trades.remove(1);
        c.status_mut(20, CANCELED).sz = enc_sz(SZ);
        let err = reconcile(&c).unwrap_err();
        assert_eq!((err.check, err.oid), (CHECK, Some(50)));
        assert!(err.detail.contains("took 5"), "{err}");
        // Both trades of taker 50 dropped: order 10 is canceled instead of
        // filled. The taker's statuses still say it filled.
        let mut c = valid();
        for oid in [10, 20] {
            let i = c.diff_at(oid, |k| matches!(k, DiffKind::Update { .. }));
            c.diffs.remove(i);
        }
        c.trades.drain(..2);
        let r = c.status_mut(10, FILLED);
        (r.status_id, r.sz) = (CANCELED, enc_sz(SZ));
        c.status_mut(20, CANCELED).sz = enc_sz(SZ);
        let err = reconcile(&c).unwrap_err();
        assert_eq!((err.check, err.oid), (CHECK, Some(50)));
        assert!(err.detail.contains("took no trade"), "{err}");
        // A reduce-only taker may take less than its size, never more.
        let mut c = valid();
        c.status_mut(50, OPEN).reduce_only = true;
        c.status_mut(50, OPEN).sz = enc_sz(9);
        let (_, r) = reconcile(&c).unwrap_or_else(|v| panic!("{v}"));
        assert_eq!((r.fills, r.fills_size_confirmed), (3, 1));
        c.status_mut(50, OPEN).sz = enc_sz(6);
        assert_eq!(reconcile(&c).unwrap_err().check, CHECK);
    }

    /// A TWAP slice has no status: its trades are not dated or sized by
    /// the taker, and they pass. The one that empties order 10 is still
    /// dated twice, by that order's `filled` status; the one that leaves
    /// order 20 resting is dated by the trade file alone.
    #[test]
    fn a_twap_taker_is_not_checked_against_statuses() {
        let mut c = valid();
        c.statuses.retain(|r| r.oid != 50);
        for t in &mut c.trades[..2] {
            t.taker_twap = true;
        }
        let (_, r) = reconcile(&c).unwrap_or_else(|v| panic!("{v}"));
        assert_eq!(r.fills, 3);
        assert_eq!((r.fills_time_confirmed, r.fills_size_confirmed), (2, 1));
        // The same trades by an order with no status are a failure.
        for t in &mut c.trades[..2] {
            t.taker_twap = false;
        }
        assert_eq!(
            reconcile(&c).unwrap_err().check,
            "a trade happens when its taker order arrives"
        );
    }
}
