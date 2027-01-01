//! Maker fill toxicity by taker type (ROADMAP.md M17,
//! `docs/toxicity-plan.md`).
//!
//! Every maker fill that happened is tagged by the execution that took it:
//! all trades of one taker oid in one block. Three tags, from trade fields
//! only (no user ids, addresses or labels): whether the taker is a TWAP
//! slice, the execution's traded notional in USD, and the number of
//! distinct prices it traded at. [`run`] marks each fill to the mid at the
//! study's horizons, as [`crate::study`] does, and sums the markouts by
//! side for every bucket of every tag.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::book::Book;
use crate::event::{Event, EventKind, Side};
use crate::num::Scale;
use crate::oxford::Trade;
use crate::replay::{Replay, ReplayConfig, ReplayError};
use crate::study::{Markout, future_mid};

/// Upper edges of the size buckets in USD: under $1,000, $1,000 to
/// $10,000, $10,000 to $100,000, and $100,000 and over.
pub const SIZE_EDGES_USD: [f64; 3] = [1_000.0, 10_000.0, 100_000.0];

/// Number of size buckets.
pub const SIZE_BUCKETS: usize = SIZE_EDGES_USD.len() + 1;

/// Number of levels buckets: 1, 2, and 3 or more prices.
pub const LEVEL_BUCKETS: usize = 3;

/// What the data says about the taker of one fill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tags {
    /// The taker is a TWAP slice.
    pub twap: bool,
    /// Traded notional of the taker's execution in its block, USD.
    pub notional_usd: f64,
    /// Distinct prices the execution traded at.
    pub levels: u32,
}

impl Tags {
    /// Size bucket, 0 to 3 (see [`SIZE_EDGES_USD`]).
    pub fn size_bucket(&self) -> usize {
        SIZE_EDGES_USD.partition_point(|&e| e <= self.notional_usd)
    }

    /// Levels bucket: 0 for one price, 1 for two, 2 for three or more.
    pub fn level_bucket(&self) -> usize {
        usize::try_from(self.levels.clamp(1, 3) - 1).unwrap_or(0)
    }
}

/// Tag every trade by its taker execution: the trades with the same taker
/// oid and block time.
#[allow(clippy::cast_precision_loss)]
pub fn tag_trades(trades: &[Trade], scale: Scale) -> Vec<Tags> {
    let div = 10f64.powi(i32::try_from(scale.px_decimals + scale.sz_decimals).unwrap_or(0));
    // Keep tick-lots until the whole execution has been summed. On a perp
    // all the bucket edges are at most 10^11 tick-lots, well within the
    // exact integer range of f64. Dividing each fill first can put a sum
    // just below its edge, and even change its bucket with fill order.
    let mut tick_lots: FxHashMap<(u64, u64), f64> = FxHashMap::default();
    let mut prices: FxHashSet<(u64, u64, i64)> = FxHashSet::default();
    let mut levels: FxHashMap<(u64, u64), u32> = FxHashMap::default();
    for t in trades {
        let key = (t.taker_oid, t.ts_ns);
        *tick_lots.entry(key).or_default() += t.px.0 as f64 * t.sz.0 as f64;
        if prices.insert((t.taker_oid, t.ts_ns, t.px.0)) {
            *levels.entry(key).or_default() += 1;
        }
    }
    trades
        .iter()
        .map(|t| {
            let key = (t.taker_oid, t.ts_ns);
            Tags {
                twap: t.taker_twap,
                notional_usd: tick_lots[&key] / div,
                levels: levels[&key],
            }
        })
        .collect()
}

/// Markouts of the maker fills in one bucket.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    /// Fills.
    pub fills: u64,
    /// Notional of the fills, quote currency.
    pub notional: f64,
    /// Markouts of bid fills and ask fills, one per horizon.
    pub by_side: [Vec<Markout>; 2],
}

impl Cell {
    fn new(horizons: usize) -> Self {
        let none = vec![Markout::default(); horizons];
        Self {
            by_side: [none.clone(), none],
            ..Self::default()
        }
    }

    /// Side-balanced markout at horizon `h` in bps: the mean of the bid
    /// and ask sides. `None` unless both sides have a fill there.
    pub fn side_balanced_bps(&self, h: usize) -> Option<f64> {
        Some(f64::midpoint(
            self.by_side[0].get(h)?.bps()?,
            self.by_side[1].get(h)?.bps()?,
        ))
    }
}

/// Maker fill markouts of one replay, by taker tag.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Horizons, ns.
    pub horizons_ns: Vec<u64>,
    /// All maker fills.
    pub all: Cell,
    /// Fills against TWAP slices (index 0) and other takers (index 1).
    pub twap: [Cell; 2],
    /// Fills against non-TWAP takers, by size bucket.
    pub size: [Cell; SIZE_BUCKETS],
    /// Fills against non-TWAP takers, by levels bucket.
    pub levels: [Cell; LEVEL_BUCKETS],
}

/// Run the M17 tagging and markouts over a reconciled replay. `trades` are
/// the trades behind the fills, the k-th fill event being `trades[k]`
/// (as [`crate::oxford::Joined`] gives them). A fill is marked to the mid
/// after the first block at or past its time plus each horizon. Ties use
/// the first block even at horizon zero. A missing mid at that block or
/// an overflowing deadline leaves the fill out of that horizon's sums.
///
/// # Errors
///
/// Returns the replay's first error; reconcile the data first.
///
/// # Panics
///
/// If `trades` does not have one trade per fill event, in order.
#[allow(clippy::cast_precision_loss)]
pub fn run(
    book: Book,
    events: &[Event],
    trades: &[Trade],
    scale: Scale,
    horizons_ns: &[u64],
) -> Result<Report, ReplayError> {
    let mut mids: Vec<(u64, Option<f64>)> = Vec::new();
    Replay::new(book, events, ReplayConfig::default()).run(|book, b| {
        let mid = book
            .best_bid()
            .zip(book.best_ask())
            .map(|(b, a)| f64::midpoint(b.0 as f64, a.0 as f64));
        mids.push((b.ts_ns, mid));
    })?;
    let tags = tag_trades(trades, scale);
    let px_div = 10f64.powi(i32::try_from(scale.px_decimals).unwrap_or(0));
    let sz_div = 10f64.powi(i32::try_from(scale.sz_decimals).unwrap_or(0));
    let cell = || Cell::new(horizons_ns.len());
    let mut r = Report {
        horizons_ns: horizons_ns.to_vec(),
        all: cell(),
        twap: [cell(), cell()],
        size: std::array::from_fn(|_| cell()),
        levels: std::array::from_fn(|_| cell()),
    };
    let mut k = 0;
    let mut marks = vec![None; horizons_ns.len()];
    for e in events {
        let EventKind::Fill { before, after } = e.kind else {
            continue;
        };
        let t = &trades[k];
        let tag = tags[k];
        k += 1;
        assert!(
            t.maker_oid == e.oid
                && t.ts_ns == e.ts_ns
                && t.px == e.px
                && t.maker_side == e.side
                && before.0.checked_sub(after.0) == Some(t.sz.0),
            "trade {k} does not match its fill event"
        );
        let (px, size) = (t.px.0 as f64, t.sz.0 as f64 / sz_div);
        let notional = size * px / px_div;
        for (m, &h) in marks.iter_mut().zip(horizons_ns) {
            *m = future_mid(&mids, t.ts_ns, h).map(|mid| {
                let edge = match t.maker_side {
                    Side::Bid => mid - px,
                    Side::Ask => px - mid,
                };
                size * edge / px_div
            });
        }
        let side_ix = usize::from(t.maker_side == Side::Ask);
        let mut cells = vec![&mut r.all, &mut r.twap[usize::from(!tag.twap)]];
        if !tag.twap {
            cells.push(&mut r.size[tag.size_bucket()]);
            cells.push(&mut r.levels[tag.level_bucket()]);
        }
        for c in cells {
            c.fills += 1;
            c.notional += notional;
            for (h, pnl) in marks.iter().enumerate() {
                if let Some(pnl) = *pnl {
                    let m = &mut c.by_side[side_ix][h];
                    m.fills += 1;
                    m.notional += notional;
                    m.pnl += pnl;
                }
            }
        }
    }
    assert_eq!(k, trades.len(), "more trades than fill events");
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::num::{Px, Sz};

    fn trade(ts_ns: u64, px: i64, sz: u64, taker_oid: u64, taker_twap: bool) -> Trade {
        Trade {
            ts_ns,
            px: Px(px),
            sz: Sz(sz),
            maker_side: Side::Bid,
            maker_oid: 1,
            taker_oid,
            taker_twap,
            off_book: false,
        }
    }

    #[test]
    fn an_execution_is_one_taker_oid_in_one_block() {
        // Prices in cents and sizes in 0.001: 100.00 x 5.000 = $500.
        let scale = Scale {
            px_decimals: 2,
            sz_decimals: 3,
        };
        let t = [
            trade(1, 10_000, 5_000, 7, false),
            trade(1, 9_990, 20_000, 7, false),
            trade(1, 9_990, 1_000, 8, true),
            trade(2, 9_980, 100_000, 7, false),
            trade(1, 9_980, 1, 7, false),
        ];
        let tags = tag_trades(&t, scale);
        // Taker 7 at block 1: 500 + 1998 + 0.0998 at three prices.
        assert_eq!(tags[0].levels, 3);
        assert!((tags[0].notional_usd - 2_498.099_8).abs() < 1e-6);
        assert_eq!(tags[0], tags[1]);
        assert_eq!(tags[0], tags[4]);
        assert_eq!(tags[0].size_bucket(), 1);
        assert_eq!(tags[0].level_bucket(), 2);
        // TWAP slice at block 1: its own execution.
        assert!(tags[2].twap && tags[2].levels == 1);
        assert_eq!(tags[2].size_bucket(), 0);
        // Taker 7 again at block 2: a new execution, $9,980.
        assert_eq!(tags[3].levels, 1);
        assert_eq!(tags[3].level_bucket(), 0);
        assert_eq!(tags[3].size_bucket(), 1);
    }

    #[test]
    fn an_execution_split_across_makers_stays_on_the_size_boundary() {
        // $10.02 + $128.17 + $861.81 is exactly $1,000. Scaling each
        // fill before summing used to place all three below that edge.
        for (i, factor) in [1, 10, 100].into_iter().enumerate() {
            for (lots, bucket) in [
                (86_181 * factor - 1, i),
                (86_181 * factor, i + 1),
                (86_181 * factor + 1, i + 1),
            ] {
                let mut fills = [1_002 * factor, 12_817 * factor, lots]
                    .map(|sz| trade(1, 10_000, sz, 7, false));
                for _ in 0..fills.len() {
                    let tags = tag_trades(&fills, Scale::perp(2));
                    assert!(tags.iter().all(|t| t.size_bucket() == bucket));
                    fills.rotate_left(1);
                }
            }
        }
    }

    #[test]
    fn size_buckets_include_their_lower_edge() {
        let at = |n| Tags {
            twap: false,
            notional_usd: n,
            levels: 1,
        };
        assert_eq!(at(999.99).size_bucket(), 0);
        assert_eq!(at(1_000.0).size_bucket(), 1);
        assert_eq!(at(10_000.0).size_bucket(), 2);
        assert_eq!(at(100_000.0).size_bucket(), 3);
        assert_eq!(at(5e6).size_bucket(), 3);
    }

    fn score_one(t: Trade) {
        let mut book = Book::default();
        book.add(1, Side::Bid, Px(100), Sz(5), None).unwrap();
        let event = Event {
            ts_ns: 1,
            block: Some(1),
            seq: 1,
            oid: 1,
            side: Side::Bid,
            px: Px(100),
            kind: EventKind::Fill {
                before: Sz(5),
                after: Sz(3),
            },
            class: crate::event::Class::Taker,
        };
        run(book, &[event], &[t], Scale::perp(2), &[0]).unwrap();
    }

    #[test]
    #[should_panic(expected = "does not match its fill event")]
    fn audit_reject_wrong_maker_side() {
        let mut t = trade(1, 100, 2, 8, false);
        t.maker_side = Side::Ask;
        score_one(t);
    }

    #[test]
    #[should_panic(expected = "does not match its fill event")]
    fn audit_reject_wrong_executed_quantity() {
        score_one(trade(1, 100, 5, 8, false));
    }
}
