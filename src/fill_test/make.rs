//! From a verified recording to a test.

use std::fmt::Write as _;

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value, json};

use super::market::{AskLine, BlockLine, BookLine, Fills, Row, px_text, side_text, sz_text};
use super::{FillTest, FillTestError, Result, run, score};
use crate::book::Book;
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::fidelity;
use crate::num::{Px, Scale, Sz};
use crate::reconcile::Reconciled;
use crate::replay::{Block, Replay, next_block};

/// How [`make()`] picks orders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// At most this many orders in each of the three groups.
    pub per_group: usize,
    /// Fixes the random order in which candidates are tried.
    pub seed: u64,
    /// Count a removal of unknown reason as the owner's cancel: for node
    /// data read without order statuses ([`fidelity::candidates_with`]).
    pub unknown_is_cancel: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            per_group: 500,
            seed: 0,
            unknown_is_cancel: false,
        }
    }
}

/// What the recording says about an order.
struct Truth {
    side: Side,
    px: Px,
    sz: Sz,
    /// Index of its add event, and of its removal.
    events: (usize, Option<usize>),
    /// Block of each.
    blocks: (usize, Option<usize>),
    canceled: bool,
    /// Canceled after an unscheduled trade at its side and price in the
    /// same block: the block ran takers more than once, and `orders.jsonl`
    /// could not say which cancel came first.
    late_cancel: bool,
    /// Canceled before a scheduled trade that reaches its price in the same
    /// block (a scheduled cancel ahead of a TWAP slice): the texts have
    /// every scheduled trade run ahead of the cancels of its block.
    early_cancel: bool,
    /// A trade went past it ([`passed_over`]): the matching skipped it (its
    /// owner's own order came against it, say) and canceled it on the
    /// spot. `orders.jsonl` has no way to say so, and a scheduled trade
    /// does it ahead of the block's cancels, where the order still rests.
    skipped: bool,
    fills: Fills,
}

/// Every trade against a resting order, by side and price: the event's
/// index and block, in order.
type Trades = FxHashMap<(Side, Px), Vec<(usize, usize)>>;

/// Whether anything traded at `level` in blocks `from..=to`.
fn trades_in(trades: &Trades, level: (Side, Px), from: usize, to: usize) -> bool {
    trades.get(&level).is_some_and(|at| {
        at.get(at.partition_point(|t| t.1 < from))
            .is_some_and(|t| t.1 <= to)
    })
}

/// Size `e` trades, given the book before it.
fn traded(book: &Book, e: &Event) -> Sz {
    match e.kind {
        EventKind::Fill { before, after } => Sz(before.0.saturating_sub(after.0)),
        EventKind::Remove {
            reason: RemoveReason::Fill,
        } => book.size_of(e.oid).unwrap_or_default(),
        _ => Sz(0),
    }
}

fn blocks_of(events: &[Event]) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    while let Some(b) = next_block(events, out.last().map_or(0, |b| b.end), out.len() as u64) {
        out.push(b);
    }
    out
}

fn apply(book: &mut Book, e: &Event) -> Result<()> {
    book.apply(e)
        .map_err(|e| FillTestError::new(format!("the recording does not replay: {e}")))
}

/// Read what happened to each order of `wanted`.
fn truths(
    start: &Book,
    events: &[Event],
    blocks: &[Block],
    wanted: &FxHashSet<u64>,
) -> Result<(FxHashMap<u64, Truth>, Trades)> {
    let mut book = start.clone();
    let mut truths: FxHashMap<u64, Truth> = FxHashMap::default();
    let mut trades = Trades::default();
    for (b, block) in blocks.iter().enumerate() {
        let mut taken: FxHashSet<(Side, Px)> = FxHashSet::default();
        // The wanted orders canceled so far in this block.
        let mut gone: Vec<(u64, Side, Px)> = Vec::new();
        for (n, e) in (block.start..).zip(&events[block.start..block.end]) {
            let lots = traded(&book, e);
            if lots.0 > 0 {
                trades.entry((e.side, e.px)).or_default().push((n, b));
                if e.class == Class::Lead {
                    for &(oid, side, px) in &gone {
                        let reached = match side {
                            Side::Bid => e.px <= px,
                            Side::Ask => e.px >= px,
                        };
                        if side == e.side && reached {
                            truths.get_mut(&oid).expect("a wanted order").early_cancel = true;
                        }
                    }
                } else {
                    taken.insert((e.side, e.px));
                }
                for oid in passed_over(&book, e) {
                    if let Some(t) = truths.get_mut(&oid) {
                        t.skipped = true;
                    }
                }
            }
            if wanted.contains(&e.oid) {
                if let EventKind::Add { sz, .. } = e.kind {
                    truths.insert(
                        e.oid,
                        Truth {
                            side: e.side,
                            px: e.px,
                            sz,
                            events: (n, None),
                            blocks: (b, None),
                            canceled: false,
                            late_cancel: false,
                            early_cancel: false,
                            skipped: false,
                            fills: Fills::default(),
                        },
                    );
                } else if let Some(t) = truths.get_mut(&e.oid) {
                    if lots.0 > 0 {
                        t.fills.push(b, lots);
                    }
                    if let EventKind::Remove { reason } = e.kind {
                        t.events.1 = Some(n);
                        t.blocks.1 = Some(b);
                        t.canceled = reason != RemoveReason::Fill;
                        t.late_cancel = t.canceled && taken.contains(&(e.side, e.px));
                        if t.canceled {
                            gone.push((e.oid, e.side, e.px));
                        }
                    }
                }
            }
            apply(&mut book, e)?;
        }
    }
    Ok((truths, trades))
}

fn group(t: &Truth, trades: &Trades) -> usize {
    if !t.fills.0.is_empty() {
        return 0;
    }
    let passed = trades.get(&(t.side, t.px)).is_some_and(|at| {
        let next = at.partition_point(|&(n, _)| n < t.events.0);
        at.get(next)
            .is_some_and(|&(n, _)| t.events.1.is_none_or(|end| n < end))
    });
    if passed { 1 } else { 2 }
}

/// `SplitMix64`'s output step, to put orders in a fixed random order.
fn mix(v: u64) -> u64 {
    let mut z = v.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

struct Picked {
    /// Order id and group, by place in the recording.
    orders: Vec<(u64, usize)>,
    /// Candidates in each group.
    candidates: [usize; 3],
}

/// Up to `per_group` orders of each group, no two of which rest at one side
/// and price while something trades there.
fn pick(truths: &FxHashMap<u64, Truth>, trades: &Trades, opts: Options) -> Picked {
    let mut groups: [Vec<u64>; 3] = Default::default();
    for (&oid, t) in truths {
        groups[group(t, trades)].push(oid);
    }
    let candidates = [groups[0].len(), groups[1].len(), groups[2].len()];
    let mut used: FxHashMap<(Side, Px), Vec<(usize, usize)>> = FxHashMap::default();
    let mut orders = Vec::new();
    for (g, mut oids) in groups.into_iter().enumerate() {
        oids.sort_unstable_by_key(|&oid| (mix(mix(opts.seed) ^ oid), oid));
        let mut n = 0;
        for oid in oids {
            if n == opts.per_group {
                break;
            }
            let t = &truths[&oid];
            let (from, to) = (t.blocks.0, t.blocks.1.unwrap_or(usize::MAX));
            let level = used.entry((t.side, t.px)).or_default();
            if level
                .iter()
                .any(|&(a, b)| trades_in(trades, (t.side, t.px), from.max(a), to.min(b)))
            {
                continue;
            }
            level.push((from, to));
            orders.push((oid, g));
            n += 1;
        }
    }
    orders.sort_unstable_by_key(|(oid, _)| truths[oid].events.0);
    Picked { orders, candidates }
}

fn opening(book: &Book, scale: Scale) -> BookLine {
    let side = |side| {
        book.levels_best_first(side)
            .flat_map(|(px, _)| {
                book.level_orders(side, px)
                    .into_iter()
                    .map(move |(oid, sz)| (oid, px_text(px, scale), sz_text(sz, scale)))
            })
            .collect()
    };
    BookLine {
        bids: side(Side::Bid),
        asks: side(Side::Ask),
    }
}

fn line(out: &mut String, value: &impl serde::Serialize) {
    let text = serde_json::to_string(value).expect("plain data serializes");
    writeln!(out, "{text}").expect("writing to a string");
}

/// The resting orders a trade on `e` goes past: those at a better price, and
/// those ahead of it at its own. An order a fill has emptied, whose removal
/// is still to come, is not one of them.
fn passed_over(book: &Book, e: &Event) -> Vec<u64> {
    let mut out = Vec::new();
    for (px, _) in book.levels_best_first(e.side) {
        let level = book.level_orders(e.side, px);
        let ahead = level.iter().take_while(|o| px != e.px || o.0 != e.oid);
        out.extend(ahead.filter(|o| o.1.0 > 0).map(|o| o.0));
        if px == e.px {
            break;
        }
    }
    out
}

/// Each picked order's block, and how many of that block's rows come first.
type Places = FxHashMap<u64, (usize, usize)>;

/// The recording with the picked orders taken out, and their places.
fn market(
    start: &Book,
    events: &[Event],
    blocks: &[Block],
    picked: &FxHashSet<u64>,
    scale: Scale,
) -> Result<(String, Places)> {
    let mut out = String::new();
    line(&mut out, &opening(start, scale));
    let mut book = start.clone();
    let mut places = Places::default();
    for (i, block) in blocks.iter().enumerate() {
        let mut rows: Vec<Row> = Vec::new();
        // A trade joins the one before it unless a picked order arrived in
        // between: only the later part can reach that order.
        let mut join = false;
        // The orders the exchange cancels in this block. One that a trade
        // goes past first was skipped by the matching (its owner's own
        // order came against it, say) and canceled on the spot: the
        // recording has the cancel after the trade, and it is written
        // before, where it ran.
        let canceled: FxHashSet<u64> = events[block.start..block.end]
            .iter()
            .filter(
                |e| matches!(e.kind, EventKind::Remove { reason } if reason != RemoveReason::Fill),
            )
            .map(|e| e.oid)
            .collect();
        let mut skipped: FxHashSet<u64> = FxHashSet::default();
        for e in &events[block.start..block.end] {
            let lots = traded(&book, e);
            let ours = picked.contains(&e.oid);
            if lots.0 > 0 {
                if !canceled.is_empty() {
                    for oid in passed_over(&book, e) {
                        if canceled.contains(&oid) && !picked.contains(&oid) && skipped.insert(oid)
                        {
                            rows.push(Row::Skip(oid));
                        }
                    }
                }
                let scheduled = e.class == Class::Lead;
                match rows.last_mut() {
                    Some(Row::Take {
                        side,
                        px,
                        sz,
                        scheduled: s,
                    }) if join && (*side, *px, *s) == (e.side, e.px, scheduled) => sz.0 += lots.0,
                    _ => rows.push(Row::Take {
                        side: e.side,
                        px: e.px,
                        sz: lots,
                        scheduled,
                    }),
                }
                join = true;
            } else {
                match e.kind {
                    EventKind::Add { .. } if ours => {
                        places.insert(e.oid, (i, rows.len()));
                        join = false;
                    }
                    EventKind::Add { sz, insert_before } => rows.push(Row::Add {
                        oid: e.oid,
                        side: e.side,
                        px: e.px,
                        sz,
                        before: insert_before,
                    }),
                    EventKind::Resize { after, .. } => rows.push(Row::Resize(e.oid, after)),
                    EventKind::Remove { reason }
                        if reason != RemoveReason::Fill && !ours && !skipped.contains(&e.oid) =>
                    {
                        rows.push(Row::Cancel(e.oid));
                    }
                    _ => {}
                }
            }
            apply(&mut book, e)?;
        }
        line(
            &mut out,
            &BlockLine {
                i,
                height: block.height,
                time_ns: block.ts_ns,
                events: rows
                    .into_iter()
                    .map(|r| match r.to_json(scale) {
                        Value::Array(cells) => cells,
                        _ => unreachable!("a row is an array"),
                    })
                    .collect(),
            },
        );
    }
    Ok((out, places))
}

/// Make a test from a recording that passed its checks.
///
/// # Errors
///
/// If the recording does not start from the whole book (an hour in the
/// Oxford format), if no order qualifies, or if plain price-time priority
/// over the public texts ([`super::solve`]) does not reach every real
/// answer.
pub fn make(recording: Reconciled<'_>, scale: Scale, opts: Options) -> Result<FillTest> {
    if !recording.starts_from_whole_book() {
        return Err(FillTestError::new(
            "the recording does not start from the whole book: it holds only the older \
             orders that its own events touch, and a test needs every order that was \
             resting. Use a node's recording that starts at a checkpoint",
        ));
    }
    build(&recording.into_replay(), scale, opts)
}

/// [`make()`] from a replay not yet started.
fn build(replay: &Replay<'_>, scale: Scale, opts: Options) -> Result<FillTest> {
    let (start, events) = (replay.book(), replay.events());
    let blocks = blocks_of(events);
    let anchors: FxHashSet<u64> = events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::Add { insert_before, .. } => insert_before,
            _ => None,
        })
        .collect();
    let post_only: FxHashSet<u64> = events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::Add { .. }) && e.class == Class::Maker)
        .map(|e| e.oid)
        .collect();
    let wanted: FxHashSet<u64> = fidelity::candidates_with(events, opts.unknown_is_cancel)
        .eligible
        .into_iter()
        .filter(|oid| post_only.contains(oid) && !anchors.contains(oid))
        .collect();
    let (mut truths, trades) = truths(start, events, &blocks, &wanted)?;
    let candidates = truths.len();
    truths.retain(|_, t| !t.late_cancel && !t.early_cancel && !t.skipped);
    let late_cancels = candidates - truths.len();
    let picked = pick(&truths, &trades, opts);
    if picked.orders.is_empty() {
        return Err(FillTestError::new("no order in the recording qualifies"));
    }
    let taken = picked.orders.iter().map(|&(oid, _)| oid).collect();
    let (market, places) = market(start, events, &blocks, &taken, scale)?;
    let mut orders = String::new();
    let mut rows = Vec::new();
    for (id, &(oid, g)) in (1_u32..).zip(&picked.orders) {
        let t = &truths[&oid];
        line(
            &mut orders,
            &AskLine {
                id,
                side: side_text(t.side).into(),
                px: px_text(t.px, scale),
                sz: sz_text(t.sz, scale),
                place: places[&oid],
                cancel: t.blocks.1.filter(|_| t.canceled),
            },
        );
        rows.push(json!({
            "id": id, "group": score::GROUPS[g], "end": t.blocks.1,
            "fills": t.fills.to_json(scale),
        }));
    }
    let count = |g| picked.orders.iter().filter(|o| o.1 == g).count();
    let counts: serde_json::Map<String, Value> = (0..3)
        .map(|g| {
            let row = json!({"candidates": picked.candidates[g], "asked": count(g)});
            (score::GROUPS[g].to_owned(), row)
        })
        .collect();
    let answers = json!({
        "schema": 1, "blocks": blocks.len(), "per_group": opts.per_group, "seed": opts.seed,
        "groups": counts, "left_out_canceled_after_trade": late_cancels, "answers": rows,
    });
    let test = FillTest {
        market,
        orders,
        answers: format!("{answers}\n"),
    };
    let solved = score::score(
        &test.answers,
        &test.orders,
        &run::solve(&test.market, &test.orders)?,
    )?;
    if !solved.perfect() {
        return Err(FillTestError::new(format!(
            "price-time priority does not reach every real answer, so no test was made: {}",
            solved.to_json()
        )));
    }
    Ok(test)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::ReplayConfig;
    use crate::source::{Market, OxfordFiles, Source, Window};

    /// Real skipped orders. [`make()`] refuses this sample for its partial
    /// opening book, so this goes around that check: in these 180 s the
    /// matching went past 14 resting orders and canceled them, and once
    /// each cancel is written where it ran, price-time priority over the
    /// texts reaches every real answer.
    #[test]
    fn the_orders_the_matching_skipped_in_the_oxford_sample_are_written_before_their_trades() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/oxford");
        let part = |name| format!("{dir}/btc_20251201_00_{name}").into();
        let market = Market::perp("BTC", 5);
        let hour = OxfordFiles {
            diffs: part("book_diffs.jsonl.gz"),
            statuses: part("order_statuses.bin.gz"),
            trades: part("trades.jsonl.gz"),
        };
        if !hour.diffs.exists() {
            // The fixture is not in the published crate.
            return;
        }
        let loaded = hour.load(&market, Window::default()).unwrap();
        let verified = loaded.verify(ReplayConfig::default()).unwrap();
        let test = build(&verified.into_replay(), market.scale, Options::default()).unwrap();
        assert_eq!(test.market.matches(r#","skipped"]"#).count(), 14);
    }
}
