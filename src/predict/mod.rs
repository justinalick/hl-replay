//! What a resting order knew, and what happened to it next: rows for models
//! of fills, cancels and bad fills (`docs/order-outcomes-plan.md`).
//!
//! [`features`] describes an order's place from the book and the recent tape
//! alone. [`rows`] walks a verified replay and pairs those features with two
//! kinds of outcome:
//!
//! - [`Placed`]: an order still resting when its placement block closed, and
//!   whether a fill or a removal came first.
//! - [`Hit`]: a maker fill, described by the book **one block earlier**, with
//!   its profit against the later mid.
//!
//! Features never read an event of a later block. [`Models`] turns them into
//! chances of a fill or a removal, and into a bad-fill score that ranks fills
//! and is not a probability (`docs/order-outcomes.md`).
//!
//! ```
//! use hyperghost::book::Book;
//! use hyperghost::predict::{Models, Tape, features};
//! use hyperghost::{Px, Scale, Side, Sz};
//!
//! let scale = Scale::for_coin("SOL").unwrap();
//! let mut book = Book::default();
//! book.add(1, Side::Bid, Px(120_000), Sz(500), None)?;
//! book.add(2, Side::Bid, Px(120_000), Sz(100), None)?; // yours
//! book.add(3, Side::Ask, Px(120_010), Sz(900), None)?;
//!
//! // Once per block: its time, the mid, USD traded into bids and into asks.
//! let mut tape = Tape::default();
//! for second in 0..=60 {
//!     tape.push(second * 1_000_000_000, Some(120_005.0), [0.0, 250.0]);
//! }
//!
//! // Your bid: 100 lots with 500 lots ahead of it.
//! let order = (Side::Bid, Px(120_000), Sz(100), Sz(500));
//! let x = features(&book, &tape, scale, order).unwrap();
//! let models = Models::july_2026("SOL").unwrap();
//! let odds = models.first(&x, false, 10).unwrap();
//! assert!((odds.neither + odds.fill + odds.removed - 1.0).abs() < 1e-9);
//! let bad = models.bad_fill_score(&x, 2_000_000_000, 1).unwrap();
//! assert!((0.0..=1.0).contains(&bad));
//! assert!(models.bad_fill_score(&x, 2_000_000_000, 10).is_none()); // 1 s only
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod model;

pub use model::{FirstOdds, Models};

use rustc_hash::FxHashMap;

use crate::book::{Book, BookError};
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::num::{Px, Scale, Sz};
use crate::study::future_mid;

const S: u64 = 1_000_000_000;

/// Trailing windows of the tape features, ns.
pub const LOOKBACKS_NS: [u64; 3] = [S, 10 * S, 60 * S];

/// Longest horizon followed, ns. Rows closer than this to the end of the
/// recording are left out, and so are rows closer to its start than the
/// longest lookback.
pub const LONGEST_NS: u64 = 60 * S;

/// Price levels searched on each side for size ahead at better prices.
const MAX_LEVELS: usize = 200;

/// Names of the entries of [`Features`], in order. Amounts are `ln(1 + USD)`,
/// distances and moves are in basis points.
pub const FEATURES: [&str; 21] = [
    "ahead",
    "front",
    "better",
    "distance",
    "at_best",
    "size",
    "behind",
    "spread",
    "imbalance_1",
    "imbalance_5",
    "own_traded_1s",
    "own_traded_10s",
    "own_traded_60s",
    "other_traded_1s",
    "other_traded_10s",
    "other_traded_60s",
    "toward_1s",
    "toward_10s",
    "toward_60s",
    "volatility_10s",
    "volatility_60s",
];

/// An order's place and the market around it. See [`FEATURES`].
pub type Features = [f32; FEATURES.len()];

/// The mid and traded volume after each block so far.
#[derive(Clone, Debug, Default)]
pub struct Tape {
    ts: Vec<u64>,
    mid: Vec<Option<f64>>,
    /// Running totals: USD traded against bids, against asks, and the
    /// squared mid moves in bps.
    totals: Vec<[f64; 3]>,
}

impl Tape {
    /// Close a block: its time, the book's mid after it in price units, and
    /// the USD its trades took from resting bids and asks.
    pub fn push(&mut self, ts_ns: u64, mid: Option<f64>, traded_usd: [f64; 2]) {
        let mut t = self.totals.last().copied().unwrap_or_default();
        t[0] += traded_usd[0];
        t[1] += traded_usd[1];
        if let (Some(a), Some(b)) = (self.mid.last().copied().flatten(), mid) {
            t[2] += (1e4 * (b - a) / a).powi(2);
        }
        self.ts.push(ts_ns);
        self.mid.push(mid);
        self.totals.push(t);
    }

    /// Index of the last block at or before `lookback_ns` ago.
    fn before(&self, lookback_ns: u64) -> Option<usize> {
        let from = self.ts.last()?.checked_sub(lookback_ns)?;
        self.ts.partition_point(|&t| t <= from).checked_sub(1)
    }
}

/// Describe an order of `own_lots` at `px` with `ahead` lots before it at its
/// price, from the book and tape at a block's close. `None` if the book has
/// no two-sided quote or the tape does not reach back a minute.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
pub fn features(
    book: &Book,
    tape: &Tape,
    scale: Scale,
    (side, px, own_lots, ahead): (Side, Px, Sz, Sz),
) -> Option<Features> {
    let per_usd = 10f64.powi(i32::try_from(scale.px_decimals + scale.sz_decimals).ok()?);
    let usd = |lots: u64, p: Px| lots as f64 * p.0 as f64 / per_usd;
    let other = match side {
        Side::Bid => Side::Ask,
        Side::Ask => Side::Bid,
    };
    let top5 = |s| {
        book.levels_best_first(s)
            .filter(|(_, l)| l.total > 0)
            .take(5)
            .map(|(p, l)| (p, usd(l.total, p)))
            .collect::<Vec<_>>()
    };
    let (own, opp) = (top5(side), top5(other));
    let (best, opp_best) = (own.first()?.0, opp.first()?.0);
    let mid = f64::midpoint(best.0 as f64, opp_best.0 as f64);
    let bps = |a: Px, b: Px| 1e4 * a.0.abs_diff(b.0) as f64 / mid;
    let better: f64 = book
        .levels_best_first(side)
        .take(MAX_LEVELS)
        .take_while(|(p, _)| match side {
            Side::Bid => *p > px,
            Side::Ask => *p < px,
        })
        .map(|(p, l)| usd(l.total, p))
        .sum();
    let behind = book.level(side, px).map_or(0, |l| {
        l.total.saturating_sub(ahead.0.saturating_add(own_lots.0))
    });
    let imbalance = |n: usize| {
        let sum = |v: &[(Px, f64)]| v.iter().take(n).map(|x| x.1).sum::<f64>();
        let (a, b) = (sum(&own), sum(&opp));
        (a - b) / (a + b)
    };
    let now = *tape.totals.last()?;
    let past: Vec<usize> = LOOKBACKS_NS
        .iter()
        .map(|&l| tape.before(l))
        .collect::<Option<_>>()?;
    let me = usize::from(side == Side::Ask);
    let traded = |s: usize, w: usize| (now[s] - tape.totals[past[w]][s]).max(0.0).ln_1p();
    let toward = |w: usize| {
        let was = tape.mid[past[w]]?;
        let up = 1e4 * (tape.mid.last().copied().flatten()? - was) / was;
        Some(if side == Side::Bid { -up } else { up })
    };
    let vol = |w: usize| (now[2] - tape.totals[past[w]][2]).max(0.0).sqrt().ln_1p();
    let x = [
        usd(ahead.0, px).ln_1p(),
        f64::from(ahead.0 == 0),
        better.ln_1p(),
        bps(px, best).ln_1p(),
        f64::from(px == best),
        usd(own_lots.0, px).ln_1p(),
        usd(behind, px).ln_1p(),
        bps(best, opp_best).ln_1p(),
        imbalance(1),
        imbalance(5),
        traded(me, 0),
        traded(me, 1),
        traded(me, 2),
        traded(1 - me, 0),
        traded(1 - me, 1),
        traded(1 - me, 2),
        toward(0)?,
        toward(1)?,
        toward(2)?,
        vol(1),
        vol(2),
    ];
    Some(x.map(|v| v as f32))
}

/// What ended an order's wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum First {
    /// Nothing within [`LONGEST_NS`].
    Neither,
    /// A fill, even a partial one, this many ns after placement.
    Fill(u64),
    /// Its owner took it off (a cancel or a modify).
    Cancel(u64),
    /// The exchange took it off, or the data does not say who did.
    Other(u64),
}

/// One order at the close of its placement block.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    /// Block time, ns.
    pub ts_ns: u64,
    /// Book side.
    pub side: Side,
    /// The order was sent as good-til-canceled, not post-only.
    pub gtc: bool,
    /// Its place and the market.
    pub x: Features,
    /// What came first.
    pub first: First,
    /// How many orders this row stands for (see [`rows`]).
    pub weight: u32,
}

/// One resting order's fills in one block.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// Block time, ns.
    pub ts_ns: u64,
    /// Book side.
    pub side: Side,
    /// USD filled in the block.
    pub usd: f64,
    /// Time since placement at the previous block's close, capped at a minute, ns.
    pub age_ns: u64,
    /// Its place and the market one block before the fill.
    pub x: Features,
    /// Profit against the mid 1, 10 and 60 s after the fill, bps of the
    /// fill price, before fees.
    pub markout_bps: [f64; LOOKBACKS_NS.len()],
}

/// The rows of one recording, and what was left out.
#[derive(Clone, Debug, Default)]
pub struct Rows {
    /// Orders at placement.
    pub placed: Vec<Placed>,
    /// Maker fills.
    pub hits: Vec<Hit>,
    /// Orders added inside the usable part of the recording.
    pub adds: u64,
    /// Of those, orders gone by the close of their own block.
    pub gone_in_block: u64,
    /// Block fills of resting orders in the usable part of the recording.
    pub block_fills: u64,
    /// Of those, fills in the block the order was added in.
    pub filled_in_block: u64,
    /// Orders or fills without a two-sided quote at one of their marks.
    pub no_quote: u64,
}

/// Lots that `e` trades, given the book before it.
fn traded_lots(book: &Book, e: &Event) -> u64 {
    match e.kind {
        EventKind::Fill { before, after } => before.0.saturating_sub(after.0),
        EventKind::Remove {
            reason: RemoveReason::Fill,
        } => book.size_of(e.oid).map_or(0, |s| s.0),
        _ => 0,
    }
}

/// A fixed pseudo-random draw from an order id (`SplitMix64`).
fn mix(oid: u64) -> u64 {
    let mut z = oid.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn same_block(a: &Event, b: &Event) -> bool {
    a.ts_ns == b.ts_ns && a.block == b.block
}

/// What came first for every added order that outlived its block, by the
/// position of its add in `events`.
fn outcomes(events: &[Event]) -> FxHashMap<usize, First> {
    let mut out = FxHashMap::default();
    let mut open: FxHashMap<u64, (usize, u64)> = FxHashMap::default();
    let mut start = 0;
    for block in events.chunk_by(same_block) {
        for (i, e) in block.iter().enumerate() {
            let fill = match e.kind {
                EventKind::Add { .. } => {
                    open.insert(e.oid, (start + i, e.ts_ns));
                    continue;
                }
                EventKind::Resize { .. } => continue,
                EventKind::Fill { .. } => true,
                EventKind::Remove { reason } => reason == RemoveReason::Fill,
            };
            let std::collections::hash_map::Entry::Occupied(entry) = open.entry(e.oid) else {
                continue;
            };
            // Use the add index to distinguish orders from this block,
            // even when the previous height had the same timestamp.
            // An early partial fill leaves the order eligible at close.
            if entry.get().0 >= start {
                if matches!(e.kind, EventKind::Remove { .. }) {
                    entry.remove();
                }
                continue;
            }
            let (at, since) = entry.remove();
            let dt = e.ts_ns - since;
            out.insert(
                at,
                if dt > LONGEST_NS {
                    First::Neither
                } else if fill {
                    First::Fill(dt)
                } else if e.kind
                    == (EventKind::Remove {
                        reason: RemoveReason::Cancel,
                    })
                {
                    First::Cancel(dt)
                } else {
                    First::Other(dt)
                },
            );
        }
        start += block.len();
    }
    out.extend(open.into_values().map(|(at, _)| (at, First::Neither)));
    out
}

/// Read every row of a verified replay that starts at `start`.
///
/// Fills are rare, so every order filled first within [`LONGEST_NS`] is kept
/// with weight 1, and one in `one_in` of the others, picked by order id, with
/// weight `one_in`. Weighted sums over the rows estimate sums over all
/// orders without bias.
///
/// # Errors
///
/// Returns the book's error if an event does not apply; verify first.
///
/// # Panics
///
/// If `one_in` is zero.
#[allow(clippy::cast_precision_loss)]
#[allow(clippy::too_many_lines)] // one walk over the blocks, in order
pub fn rows(start: &Book, events: &[Event], scale: Scale, one_in: u32) -> Result<Rows, BookError> {
    let mut out = Rows::default();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Ok(out);
    };
    let div = 10f64.powi(i32::try_from(scale.px_decimals + scale.sz_decimals).unwrap_or(0));
    let ends = outcomes(events);
    let mut book = start.clone();
    let mut tape = Tape::default();
    let mut born: FxHashMap<u64, u64> = FxHashMap::default();
    let mut open_hits = Vec::new();
    let mut at = 0;
    for block in events.chunk_by(same_block) {
        let ts = block[0].ts_ns;
        let in_use = ts.saturating_sub(first.ts_ns) >= LONGEST_NS
            && last.ts_ns.saturating_sub(ts) >= LONGEST_NS;
        // Fills first, from the book as the last block left it.
        let mut adds = Vec::new();
        let mut hit: FxHashMap<u64, usize> = FxHashMap::default();
        if in_use {
            // An ID can return after removal. Only adds already encountered
            // can make a fill an intra-block fill. Count each new lifetime once.
            let mut added = FxHashMap::default();
            let mut queues = book.queue_index();
            for e in block {
                if matches!(e.kind, EventKind::Add { .. }) {
                    added.insert(e.oid, false);
                    continue;
                }
                let is_fill = matches!(
                    e.kind,
                    EventKind::Fill { .. }
                        | EventKind::Remove {
                            reason: RemoveReason::Fill
                        }
                );
                if !is_fill {
                    continue;
                }
                if let Some(counted) = added.get_mut(&e.oid) {
                    if !*counted {
                        out.block_fills += 1;
                        out.filled_in_block += 1;
                        *counted = true;
                    }
                    continue;
                }
                if hit.contains_key(&e.oid) {
                    continue;
                }
                hit.insert(e.oid, usize::MAX);
                out.block_fills += 1;
                let x = book.order(e.oid).and_then(|(side, px, sz)| {
                    let ahead = queues.ahead(e.oid)?;
                    features(&book, &tape, scale, (side, px, sz, ahead))
                });
                let Some(x) = x else {
                    out.no_quote += 1;
                    continue;
                };
                hit.insert(e.oid, open_hits.len());
                // The next block's time is unknown at the scoring close.
                let age = born
                    .get(&e.oid)
                    .zip(tape.ts.last())
                    .map_or(LONGEST_NS, |(born, close)| close - born);
                open_hits.push((e.px, 0u64, age.min(LONGEST_NS), x, e.side, ts));
            }
        }
        let mut traded = [0.0; 2];
        for (i, e) in block.iter().enumerate() {
            let lots = traded_lots(&book, e);
            if lots > 0 {
                traded[usize::from(e.side == Side::Ask)] += lots as f64 * e.px.0 as f64 / div;
                if let Some(h) = hit.get(&e.oid).and_then(|&i| open_hits.get_mut(i)) {
                    h.1 += lots;
                }
            }
            book.apply(e)?;
            match e.kind {
                EventKind::Add { .. } => {
                    born.insert(e.oid, ts);
                    adds.push((at + i, e));
                }
                EventKind::Remove { .. } => {
                    born.remove(&e.oid);
                    hit.remove(&e.oid);
                }
                _ => {}
            }
        }
        let mid = book
            .best_bid()
            .zip(book.best_ask())
            .map(|(b, a)| f64::midpoint(b.0 as f64, a.0 as f64));
        tape.push(ts, mid, traded);
        if in_use {
            let mut queues = book.queue_index();
            for (i, e) in adds {
                out.adds += 1;
                let Some(&end) = ends.get(&i) else {
                    out.gone_in_block += 1;
                    continue;
                };
                let filled = matches!(end, First::Fill(_));
                if !filled && !mix(e.oid).is_multiple_of(u64::from(one_in)) {
                    continue;
                }
                let x = book.order(e.oid).and_then(|(side, px, sz)| {
                    let ahead = queues.ahead(e.oid)?;
                    features(&book, &tape, scale, (side, px, sz, ahead))
                });
                let Some(x) = x else {
                    out.no_quote += 1;
                    continue;
                };
                out.placed.push(Placed {
                    ts_ns: ts,
                    side: e.side,
                    gtc: e.class == Class::Taker,
                    x,
                    first: end,
                    weight: if filled { 1 } else { one_in },
                });
            }
        }
        at += block.len();
    }
    let mids: Vec<(u64, Option<f64>)> = tape.ts.iter().copied().zip(tape.mid).collect();
    for (px, lots, age_ns, x, side, ts_ns) in open_hits {
        let marks = LOOKBACKS_NS.map(|h| {
            future_mid(&mids, ts_ns, h).map(|m| {
                let edge = 1e4 * (m - px.0 as f64) / px.0 as f64;
                if side == Side::Bid { edge } else { -edge }
            })
        });
        if let [Some(a), Some(b), Some(c)] = marks {
            out.hits.push(Hit {
                ts_ns,
                side,
                usd: lots as f64 * px.0 as f64 / div,
                age_ns,
                x,
                markout_bps: [a, b, c],
            });
        } else {
            out.no_quote += 1;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCALE: Scale = Scale {
        px_decimals: 0,
        sz_decimals: 0,
    };

    fn ev(secs: u64, oid: u64, side: Side, px: i64, kind: EventKind) -> Event {
        Event {
            ts_ns: secs * S,
            block: None,
            seq: 0,
            oid,
            side,
            px: Px(px),
            kind,
            class: Class::Maker,
        }
    }
    fn add(secs: u64, oid: u64, side: Side, px: i64, sz: u64) -> Event {
        let kind = EventKind::Add {
            sz: Sz(sz),
            insert_before: None,
        };
        ev(secs, oid, side, px, kind)
    }
    fn hit(secs: u64, oid: u64, side: Side, px: i64, before: u64, after: u64) -> Event {
        let kind = EventKind::Fill {
            before: Sz(before),
            after: Sz(after),
        };
        ev(secs, oid, side, px, kind)
    }
    fn gone(secs: u64, oid: u64, side: Side, px: i64, reason: RemoveReason) -> Event {
        ev(secs, oid, side, px, EventKind::Remove { reason })
    }
    fn at(x: &Features, name: &str) -> f32 {
        x[FEATURES.iter().position(|n| *n == name).unwrap()]
    }
    #[allow(clippy::cast_possible_truncation)]
    fn ln1p(v: f64) -> f32 {
        v.ln_1p() as f32
    }

    #[test]
    fn short_recording_near_clock_limit_has_no_usable_rows() {
        let mut event = add(0, 1, Side::Bid, 100, 10);
        event.ts_ns = u64::MAX;
        let r = rows(&Book::default(), &[event], SCALE, 1).unwrap();
        assert_eq!((r.adds, r.placed.len()), (0, 0));
    }

    /// A 100/102 market. Bid 3 joins 100 at 70 s behind bid 1, bid 4 rests at
    /// 99. Bid 1 trades in part at 75 s; bids 1 and 3 trade at 80 s and the
    /// best bid falls to 99. Bid 5 lives and dies inside one block.
    fn tape() -> Vec<Event> {
        use RemoveReason::{Cancel, Fill};
        use Side::{Ask, Bid};
        vec![
            add(0, 1, Bid, 100, 10),
            add(0, 2, Ask, 102, 30),
            add(1, 9, Ask, 110, 1),
            add(70, 3, Bid, 100, 5),
            add(70, 4, Bid, 99, 2),
            add(70, 5, Bid, 98, 1),
            gone(70, 5, Bid, 98, Cancel),
            hit(75, 1, Bid, 100, 10, 6),
            hit(80, 1, Bid, 100, 6, 0),
            gone(80, 1, Bid, 100, Fill),
            hit(80, 3, Bid, 100, 5, 4),
            hit(80, 3, Bid, 100, 4, 0),
            gone(80, 3, Bid, 100, Fill),
            gone(90, 4, Bid, 99, Cancel),
            add(90, 6, Bid, 101, 1),
            gone(200, 6, Bid, 101, Cancel),
            add(200, 7, Bid, 90, 1),
        ]
    }

    #[test]
    #[allow(clippy::float_cmp)] // Exact fixture parity is the assertion here.
    fn rows_match_a_tape_worked_out_by_hand() {
        let r = rows(&Book::with_capacity(8, 8), &tape(), SCALE, 1).unwrap();
        assert_eq!(
            (r.adds, r.gone_in_block, r.block_fills, r.filled_in_block),
            (4, 1, 3, 0)
        );
        let first: Vec<_> = r.placed.iter().map(|p| p.first).collect();
        assert_eq!(
            first,
            [First::Fill(10 * S), First::Cancel(20 * S), First::Neither]
        );

        // Bid 3 at placement: 10 lots at 100 ahead, nothing behind.
        let x = &r.placed[0].x;
        assert_eq!(at(x, "ahead"), ln1p(1000.0));
        assert_eq!((at(x, "front"), at(x, "at_best")), (0.0, 1.0));
        assert_eq!((at(x, "better"), at(x, "behind")), (0.0, 0.0));
        assert_eq!(at(x, "size"), ln1p(500.0));
        assert_eq!(at(x, "spread"), ln1p(1e4 * 2.0 / 101.0));
        // Bid 4, one below: all 15 lots at 100 are better.
        let x = &r.placed[1].x;
        assert_eq!((at(x, "better"), at(x, "front")), (ln1p(1500.0), 1.0));
        assert_eq!(at(x, "distance"), ln1p(1e4 / 101.0));

        // Fills: bid 1 twice, bid 3 once, each seen one block before.
        assert_eq!(r.hits.len(), 3);
        let h = &r.hits[2];
        // Placed at 70 s, scored at 75 s and filled at 80 s.
        assert_eq!((h.usd, h.age_ns), (500.0, 5 * S));
        assert_eq!(at(&h.x, "ahead"), ln1p(600.0));
        assert_eq!(at(&h.x, "own_traded_10s"), ln1p(400.0));
        assert_eq!(at(&h.x, "own_traded_1s"), ln1p(400.0));
        // The mid is (101 + 102) / 2 after 90 s and (90 + 102) / 2 after 200 s.
        assert_eq!(h.markout_bps[1], 150.0);
        assert_eq!(h.markout_bps[2], 1e4 * (96.0 - 100.0) / 100.0);
        // Bid 1's order size at 75 s is still 10, with 5 behind it.
        assert_eq!(at(&r.hits[0].x, "behind"), ln1p(500.0));
        assert_eq!(r.hits[0].age_ns, LONGEST_NS);
    }

    #[test]
    #[allow(clippy::float_cmp)] // Exact fixture parity is the assertion here.
    fn later_events_never_change_a_feature() {
        let base = tape();
        let full = rows(&Book::with_capacity(8, 8), &base, SCALE, 1).unwrap();
        // Same past up to 80 s, a different future.
        let mut other = base[..13].to_vec();
        other.push(add(81, 20, Side::Bid, 101, 50));
        other.push(add(200, 21, Side::Ask, 102, 9));
        let cut = rows(&Book::with_capacity(8, 8), &other, SCALE, 1).unwrap();
        for i in 0..2 {
            assert_eq!(full.placed[i].x, cut.placed[i].x);
        }
        for (a, b) in full.hits.iter().zip(&cut.hits) {
            assert_eq!(a.x, b.x);
        }
        assert_ne!(full.placed[1].first, cut.placed[1].first);
    }

    /// `ahead` is the caller's number. One near the largest a u64 holds
    /// wrapped around to nothing when the order's own size was added, which
    /// put the whole level behind the order.
    #[test]
    #[allow(clippy::float_cmp)] // Exact fixture parity is the assertion here.
    fn a_queue_ahead_too_large_to_add_to_leaves_nothing_behind() {
        let mut book = Book::with_capacity(8, 8);
        for e in [add(0, 1, Side::Bid, 100, 10), add(0, 2, Side::Ask, 102, 30)] {
            book.apply(&e).unwrap();
        }
        let mut tape = Tape::default();
        tape.push(0, Some(101.0), [0.0; 2]);
        tape.push(70 * S, Some(101.0), [0.0; 2]);
        let order = (Side::Bid, Px(100), Sz(1), Sz(u64::MAX));
        let x = features(&book, &tape, SCALE, order).unwrap();
        assert_eq!(at(&x, "behind"), 0.0);
        // An order really at the front has the other nine lots behind it.
        let front = (Side::Bid, Px(100), Sz(1), Sz(0));
        let x = features(&book, &tape, SCALE, front).unwrap();
        assert_eq!(at(&x, "behind"), ln1p(900.0));
    }

    #[test]
    fn outcomes_follow_surviving_adds_across_tied_heights() {
        let mut events = [
            add(1, 1, Side::Bid, 100, 5),
            add(1, 2, Side::Bid, 100, 1),
            gone(1, 2, Side::Bid, 100, RemoveReason::Cancel),
            add(1, 2, Side::Bid, 99, 1),
            hit(1, 1, Side::Bid, 100, 5, 3),
            hit(1, 1, Side::Bid, 100, 3, 2),
            gone(1, 2, Side::Bid, 99, RemoveReason::Cancel),
            gone(2, 1, Side::Bid, 100, RemoveReason::Cancel),
        ];
        for (i, e) in events.iter_mut().enumerate() {
            e.block = Some(if i < 5 {
                1
            } else if i < 7 {
                2
            } else {
                3
            });
        }
        let labels = outcomes(&events);
        assert_eq!(labels.len(), 2);
        assert_eq!(labels[&0], First::Fill(0));
        assert_eq!(labels[&3], First::Cancel(0));
    }

    #[test]
    fn sampling_keeps_fills_and_weighs_the_rest() {
        let mut events = vec![add(0, 1, Side::Bid, 100, 10), add(0, 2, Side::Ask, 102, 30)];
        events.extend((0..4000).map(|i| add(70, 100 + i, Side::Bid, 90, 1)));
        events.push(hit(71, 100, Side::Bid, 90, 1, 0));
        events.push(add(200, 3, Side::Bid, 80, 1));
        let r = rows(&Book::with_capacity(5000, 8), &events, SCALE, 20).unwrap();
        let fills = r.placed.iter().filter(|p| p.weight == 1).count();
        let total: u32 = r.placed.iter().map(|p| p.weight).sum();
        assert_eq!(fills, 1);
        assert!((3400..4600).contains(&total), "{total}");
    }

    #[test]
    fn audit_later_reuse_cannot_hide_a_resting_fill() {
        let mut events = tape();
        let original = rows(&Book::default(), &events, SCALE, 1).unwrap();
        // After the old bid has traded and left, reuse its ID at a different price.
        events.splice(
            13..13,
            [
                add(80, 3, Side::Bid, 98, 7),
                hit(80, 3, Side::Bid, 98, 7, 5),
            ],
        );
        let changed = rows(&Book::default(), &events, SCALE, 1).unwrap();
        assert_eq!(changed.hits.len(), original.hits.len());
        assert_eq!(
            changed.hits[2].x.map(f32::to_bits),
            original.hits[2].x.map(f32::to_bits)
        );
        assert_eq!(changed.hits[2].usd.to_bits(), 500.0_f64.to_bits());
        assert_eq!((changed.block_fills, changed.filled_in_block), (4, 1));
    }
}
