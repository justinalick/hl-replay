//! Latency in blocks, measured then priced (ROADMAP.md M15,
//! `docs/latency-plan.md`).
//!
//! [`reaction_delays`] measures how many blocks the book's makers take to
//! act at the prices a sweep cleared, against a placebo of blocks with no
//! fill. [`Quoter`] is the plan's fixed quoter, run through the M12
//! [`Runner`](crate::strategy::Runner) at several latencies to price each
//! extra block.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::book::Book;
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::num::{Px, Scale, Sz};
use crate::replay::{Block, Observer, Replay, ReplayConfig, ReplayError};
use crate::sim::{OrderId, SimFill, Status, Tif};
use crate::strategy::{Ctx, Strategy};

/// Delays at or above this count as "no reaction".
pub const MAX_DELAY: u64 = 50;
const BINS: usize = 51;

/// Histogram of reaction delays in blocks: index `d` for a delay of `d`
/// (1 to 50), index 0 for no reaction within 50 blocks or before the data
/// ends.
pub type DelayHistogram = [u64; BINS];

/// Reaction delays of one replay, per side (`[bid, ask]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delays {
    /// After sweeps.
    pub sweeps: [DelayHistogram; 2],
    /// After placebo blocks (no fill on the side).
    pub placebo: [DelayHistogram; 2],
    /// Delays after sweeps in ms, in 10 ms bins: index `i` covers
    /// `[10 i, 10 i + 10)` ms, the last bin everything at or above 5 s.
    /// Sweeps with no reaction are left out.
    pub sweep_ms: [[u64; 501]; 2],
}

impl Default for Delays {
    fn default() -> Self {
        Self {
            sweeps: [[0; BINS]; 2],
            placebo: [[0; BINS]; 2],
            sweep_ms: [[0; 501]; 2],
        }
    }
}

fn si(side: Side) -> usize {
    match side {
        Side::Bid => 0,
        Side::Ask => 1,
    }
}

struct Waiting {
    side: Side,
    sweep: bool,
    block: u64,
    ts_ns: u64,
    prices: Vec<Px>,
}

#[derive(Default)]
struct PxSeen {
    opening: u32,
    filled: u32,
}

#[derive(Default)]
struct ReactState {
    out: Delays,
    waiting: Vec<Waiting>,
    /// Per (side, price) touched in this block.
    seen: FxHashMap<(usize, i64), PxSeen>,
    /// Live order ids added since the last block boundary.
    added: FxHashSet<u64>,
    fill_side: [bool; 2],
    /// Reactions found in this block: index into `waiting`.
    hit: Vec<usize>,
}

impl ReactState {
    fn settle(&mut self, w: &Waiting, delay: Option<(u64, u64)>) {
        let s = si(w.side);
        let hist = if w.sweep {
            &mut self.out.sweeps[s]
        } else {
            &mut self.out.placebo[s]
        };
        match delay {
            Some((d, ns)) => {
                hist[usize::try_from(d).expect("small")] += 1;
                if w.sweep {
                    let bin = usize::try_from(ns / 10_000_000)
                        .unwrap_or(usize::MAX)
                        .min(500);
                    self.out.sweep_ms[s][bin] += 1;
                }
            }
            None => hist[0] += 1,
        }
    }
}

impl Observer for ReactState {
    fn on_event(&mut self, book: &Book, e: &Event) {
        let key = (si(e.side), e.px.0);
        let seen = self.seen.entry(key).or_insert_with(|| PxSeen {
            opening: book.level(e.side, e.px).map_or(0, |level| level.count),
            filled: 0,
        });
        match e.kind {
            EventKind::Add { .. } => {
                self.added.insert(e.oid);
            }
            EventKind::Remove { reason } => {
                let added = self.added.remove(&e.oid);
                if reason == RemoveReason::Fill {
                    self.fill_side[key.0] = true;
                    // Only orders resting at the start can clear the opening level.
                    if !added {
                        seen.filled += 1;
                    }
                }
            }
            EventKind::Fill { .. } => self.fill_side[key.0] = true,
            EventKind::Resize { .. } => {}
        }
        // An owner action at a waiting price is a reaction.
        let owner = matches!(
            e.kind,
            EventKind::Remove {
                reason: RemoveReason::Cancel
            }
        ) || matches!(e.kind, EventKind::Add { .. }) && e.class == Class::Maker;
        if owner {
            for (i, w) in self.waiting.iter().enumerate() {
                if w.side == e.side && w.prices.contains(&e.px) && !self.hit.contains(&i) {
                    self.hit.push(i);
                }
            }
        }
    }

    fn on_block_end(&mut self, book: &Book, block: &Block) {
        // Settle reactions in this block, then expire old waits.
        let mut hit = std::mem::take(&mut self.hit);
        hit.sort_unstable();
        for &i in hit.iter().rev() {
            let w = self.waiting.swap_remove(i);
            self.settle(&w, Some((block.index - w.block, block.ts_ns - w.ts_ns)));
        }
        let mut i = 0;
        while i < self.waiting.len() {
            if block.index - self.waiting[i].block >= MAX_DELAY {
                let w = self.waiting.swap_remove(i);
                self.settle(&w, None);
            } else {
                i += 1;
            }
        }
        // New sweeps and placebos.
        for side in [Side::Bid, Side::Ask] {
            let s = si(side);
            let best = match side {
                Side::Bid => book.best_bid(),
                Side::Ask => book.best_ask(),
            };
            let mut swept: Vec<Px> = self
                .seen
                .iter()
                .filter(|&(&(ks, _), v)| ks == s && v.opening != 0 && v.filled == v.opening)
                .map(|(&(_, px), _)| Px(px))
                .collect();
            let sweep = !swept.is_empty();
            if !sweep && self.fill_side[s] {
                continue;
            }
            swept.extend(best);
            swept.sort_unstable();
            swept.dedup();
            self.waiting.push(Waiting {
                side,
                sweep,
                block: block.index,
                ts_ns: block.ts_ns,
                prices: swept,
            });
        }
        self.seen.clear();
        self.added.clear();
        self.fill_side = [false; 2];
        self.hit = hit;
        self.hit.clear();
    }
}

/// Reaction delays after every sweep, and after every placebo block, of a
/// replay of `events` from `book` (`docs/latency-plan.md`, part 1).
///
/// # Errors
///
/// Returns the replay's first error; reconcile the data first.
pub fn reaction_delays(book: Book, events: &[Event]) -> Result<Delays, ReplayError> {
    let mut replay = Replay::new(book, events, ReplayConfig::default());
    let mut st = ReactState::default();
    while let Some(b) = replay.step_observed(&mut st) {
        b?;
    }
    for w in std::mem::take(&mut st.waiting) {
        st.settle(&w, None);
    }
    Ok(st.out)
}

/// The plan's fixed quoter (`docs/latency-plan.md`, part 2): one post-only
/// order of `q` lots per side, at the best price, backed off one level when
/// long (bid) or short (ask) by at least `q`, and pulled at `3 q`.
#[derive(Clone, Debug)]
pub struct Quoter {
    scale: Scale,
    q: u64,
    position: i128,
    hard_limit: Option<u64>,
    orders: [Option<OrderId>; 2],
    canceling: [bool; 2],
    /// Mid after every block: `(block time, mid in price units)`.
    pub mids: Vec<(u64, Option<f64>)>,
}

impl Quoter {
    const DOLLARS: u16 = 1_000;
    /// Notional per side, in quote currency.
    pub const NOTIONAL: f64 = Self::DOLLARS as f64;
    /// Inventory, in units of the quote size, at which a side is pulled.
    pub const LIMIT: i64 = 3;

    /// A quoter for a coin with `scale`; the size is set on the first book.
    pub fn new(scale: Scale) -> Self {
        Self {
            scale,
            q: 0,
            position: 0,
            hard_limit: None,
            orders: [None; 2],
            canceling: [false; 2],
            mids: Vec::new(),
        }
    }

    /// Limit the absolute position in lots, including the remaining size of
    /// the order on each side. Zero disables quoting. Start with a flat book
    /// and no other strategy orders. The default study has no hard limit.
    ///
    /// In this mode repricing waits for a cancel acknowledgment before sizing
    /// the replacement. An outstanding order can still fill during that wait.
    #[must_use]
    pub fn with_inventory_limit(mut self, lots: u64) -> Self {
        self.hard_limit = Some(lots);
        self
    }

    fn quote_size(&self, side: Side, px: Px) -> Option<Sz> {
        let Some(limit) = self.hard_limit else {
            return Some(Sz(self.q));
        };
        let room = match side {
            Side::Bid => i128::from(limit) - self.position,
            Side::Ask => i128::from(limit) + self.position,
        };
        let room = u64::try_from(room.max(0)).unwrap_or(u64::MAX);
        let lots = Sz(self.q.min(room));
        self.scale.check_order(px, lots).ok().map(|()| lots)
    }

    /// Quote size in lots (zero before the first book with a mid).
    pub fn size(&self) -> u64 {
        self.q
    }

    fn target(&self, book: &Book, side: Side) -> Option<Px> {
        let q = i128::from(self.q);
        let inv = self.position / q; // toward zero
        let inv = match side {
            Side::Bid => inv,
            Side::Ask => -inv,
        };
        if inv >= i128::from(Self::LIMIT) {
            return None;
        }
        let mut levels = book.levels_best_first(side).filter(|(_, l)| l.total > 0);
        let best = levels.next()?.0;
        if inv >= 1 {
            return Some(levels.next().map_or(best, |l| l.0));
        }
        Some(best)
    }

    fn set_size(&mut self, book: &Book) {
        if self.q > 0 {
            return;
        }
        let (Some(b), Some(a)) = (book.best_bid(), book.best_ask()) else {
            return;
        };
        if b.0 <= 0 || a.0 <= 0 {
            return;
        }
        // Divide twice the notional in tick-lots by the sum of the prices.
        // Round half up without rounding the mid or the notional first.
        // If the numerator overflows, even the largest price sum (below
        // 2^64) cannot bring the result back into the u64 lot range.
        let prices = u128::from(b.0.unsigned_abs()) + u128::from(a.0.unsigned_abs());
        let decimals = self
            .scale
            .px_decimals
            .saturating_add(self.scale.sz_decimals);
        self.q = 10_u128
            .checked_pow(decimals)
            .and_then(|unit| unit.checked_mul(2 * u128::from(Self::DOLLARS)))
            .and_then(|n| n.checked_add(prices / 2))
            .and_then(|n| u64::try_from(n / prices).ok())
            .unwrap_or(u64::MAX)
            .max(1);
    }

    fn act(&mut self, ctx: &mut Ctx<'_, '_>) {
        for f in ctx.new_fills() {
            let lots = i128::from(f.sz.0);
            match ctx.order(f.id).side {
                Side::Bid => self.position += lots,
                Side::Ask => self.position -= lots,
            }
        }
        self.set_size(ctx.book());
        if self.q == 0 {
            return;
        }
        for side in [Side::Bid, Side::Ask] {
            let s = si(side);
            if let Some(id) = self.orders[s] {
                match ctx.order(id).status {
                    Status::Pending | Status::Resting => {}
                    _ => {
                        self.orders[s] = None;
                        self.canceling[s] = false;
                    }
                }
            }
            let target = self.target(ctx.book(), side);
            match (self.orders[s], target) {
                (None, Some(px)) => {
                    if let Some(lots) = self.quote_size(side, px) {
                        self.orders[s] = Some(ctx.submit(side, px, lots, Tif::Alo));
                    }
                }
                (Some(id), None) => {
                    if ctx.order(id).status == Status::Resting && !self.canceling[s] {
                        ctx.cancel(id);
                        self.canceling[s] = true;
                    }
                }
                (Some(id), Some(px)) => {
                    let o = *ctx.order(id);
                    if o.status == Status::Resting && o.px != px && !self.canceling[s] {
                        if self.hard_limit.is_some() {
                            ctx.cancel(id);
                            self.canceling[s] = true;
                        } else {
                            self.orders[s] = Some(ctx.modify(id, px, Sz(self.q)));
                        }
                    }
                }
                (None, None) => {}
            }
        }
    }
}

#[allow(clippy::cast_precision_loss)]
fn mid(book: &Book) -> Option<f64> {
    Some(f64::midpoint(
        book.best_bid()?.0 as f64,
        book.best_ask()?.0 as f64,
    ))
}

impl Strategy for Quoter {
    fn on_start(&mut self, ctx: &mut Ctx<'_, '_>) {
        self.act(ctx);
    }

    fn on_block(&mut self, ctx: &mut Ctx<'_, '_>) {
        let ts = ctx.block().map_or(0, |b| b.ts_ns);
        self.mids.push((ts, mid(ctx.book())));
        self.act(ctx);
    }
}

/// Side-balanced markout sums of fills: for each side, `(notional, profit)`
/// in price units times lots, against the mid after the first block at or
/// past each fill's time plus `horizon_ns`. Supply `mids` in nondecreasing
/// time order. Ties use the first block, even at horizon zero. A missing
/// mid or overflowing deadline excludes both the profit and notional.
/// `side_of` gives each fill's side.
#[allow(clippy::cast_precision_loss)]
pub fn markout_sums(
    fills: &[SimFill],
    side_of: impl Fn(OrderId) -> Side,
    mids: &[(u64, Option<f64>)],
    horizon_ns: u64,
) -> [(f64, f64); 2] {
    let mut out = [(0.0, 0.0); 2];
    for f in fills {
        let Some(m) = crate::study::future_mid(mids, f.ts_ns, horizon_ns) else {
            continue;
        };
        let (px, sz) = (f.px.0 as f64, f.sz.0 as f64);
        let side = side_of(f.id);
        let edge = match side {
            Side::Bid => m - px,
            Side::Ask => px - m,
        };
        out[si(side)].0 += px * sz;
        out[si(side)].1 += edge * sz;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_same_block_cancel_does_not_disqualify_filled_opening_orders() {
        let mut book = Book::default();
        book.add(1, Side::Bid, Px(100), Sz(1), None).unwrap();
        let add = Event {
            ts_ns: 1,
            block: None,
            seq: 0,
            oid: 2,
            side: Side::Bid,
            px: Px(100),
            kind: EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
            class: Class::Maker,
        };
        for (canceled, filled, expected) in [(2, 1, 1), (1, 2, 0)] {
            let cancel = Event {
                seq: 1,
                oid: canceled,
                kind: EventKind::Remove {
                    reason: RemoveReason::SystemCancel(1),
                },
                class: Class::Taker,
                ..add
            };
            let fill = Event {
                seq: 2,
                oid: filled,
                kind: EventKind::Fill {
                    before: Sz(1),
                    after: Sz(0),
                },
                ..cancel
            };
            let remove = Event {
                seq: 3,
                kind: EventKind::Remove {
                    reason: RemoveReason::Fill,
                },
                ..fill
            };
            let d = reaction_delays(book.clone(), &[add, cancel, fill, remove]).unwrap();
            assert_eq!(d.sweeps[0][0], expected);
            assert_eq!(d.placebo[0][0], 0);
        }
    }

    #[test]
    fn a_partial_fill_then_a_nontrade_removal_is_not_a_sweep() {
        let mut book = Book::default();
        book.add(1, Side::Bid, Px(100), Sz(2), None).unwrap();
        for reason in [
            RemoveReason::SystemCancel(1),
            RemoveReason::Unknown,
            RemoveReason::Cancel,
            RemoveReason::Fill,
        ] {
            let fill = Event {
                ts_ns: 1,
                block: None,
                seq: 0,
                oid: 1,
                side: Side::Bid,
                px: Px(100),
                kind: EventKind::Fill {
                    before: Sz(2),
                    after: Sz(u64::from(reason != RemoveReason::Fill)),
                },
                class: Class::Taker,
            };
            let remove = Event {
                seq: 1,
                kind: EventKind::Remove { reason },
                ..fill
            };
            let d = reaction_delays(book.clone(), &[fill, remove]).unwrap();
            assert_eq!(d.sweeps[0][0], u64::from(reason == RemoveReason::Fill));
            assert_eq!(d.placebo[0][0], 0);
        }
    }

    #[test]
    fn markout_deadline_keeps_only_fills_with_a_mid() {
        let t = u64::MAX - 2;
        let fill = SimFill {
            id: OrderId(0),
            block: 1,
            ts_ns: t,
            px: Px(100),
            sz: Sz(1),
            liquidity: crate::sim::Liquidity::Maker,
        };
        let mids = [
            (t, Some(110.)),
            (t, Some(120.)),
            (t + 1, None),
            (u64::MAX, Some(125.)),
        ];
        let sums = |h| markout_sums(&[fill], |_| Side::Bid, &mids, h)[0];
        assert_eq!(sums(0), (100., 10.));
        assert_eq!(sums(1), (0., 0.));
        assert_eq!(sums(2), (100., 25.));
        assert_eq!(sums(3), (0., 0.));
        let later = SimFill {
            ts_ns: t + 1,
            ..fill
        };
        let combined = markout_sums(&[fill, later], |_| Side::Ask, &mids, 2);
        assert_eq!(combined[1], (100., -25.));
    }

    #[test]
    fn quote_size_rounds_wide_midpoints_without_losing_half_ticks() {
        let mid = 512_000_000_000_000_000;
        for (ask, expected) in [(mid, 195_313), (mid + 1, 195_313), (mid + 2, 195_312)] {
            let mut book = Book::default();
            book.add(1, Side::Bid, Px(mid - 1), Sz(1), None).unwrap();
            book.add(2, Side::Ask, Px(ask), Sz(1), None).unwrap();
            let mut q = Quoter::new(Scale {
                px_decimals: 0,
                sz_decimals: 20,
            });
            q.set_size(&book);
            assert_eq!(q.size(), expected);
        }
    }

    #[test]
    fn half_lot_quote_sizes_round_up_at_the_first_mid() {
        // 1,000 / 0.005120 is exactly 195,312.5 lots.
        for (ask, want) in [(5_120, 195_332), (5_121, 195_313), (5_122, 195_293)] {
            let mut book = Book::default();
            book.add(1, Side::Bid, Px(5_119), Sz(1), None).unwrap();
            book.add(2, Side::Ask, Px(ask), Sz(1), None).unwrap();
            let mut q = Quoter::new(Scale::perp(0));
            q.set_size(&book);
            assert_eq!(q.size(), want);
        }
    }

    #[test]
    fn quote_size_handles_invalid_mid_and_extreme_scales() {
        let mut book = Book::default();
        book.add(1, Side::Bid, Px(0), Sz(1), None).unwrap();
        book.add(2, Side::Ask, Px(i64::MAX), Sz(1), None).unwrap();
        let mut q = Quoter::new(Scale::perp(0));
        q.set_size(&book);
        assert_eq!(q.size(), 0);
        book.add(3, Side::Bid, Px(i64::MAX - 1), Sz(1), None)
            .unwrap();
        q.set_size(&book);
        assert_eq!(q.size(), 1);
        let mut huge = Quoter::new(Scale {
            px_decimals: u32::MAX,
            sz_decimals: 1,
        });
        huge.set_size(&book);
        assert_eq!(huge.size(), u64::MAX);
        assert_eq!(huge.target(&book, Side::Ask), Some(Px(i64::MAX)));
    }

    #[test]
    fn cap_clips_both_sides_and_skips_dust() {
        let mut quoter = Quoter::new(Scale::perp(5)).with_inventory_limit(3_000);
        quoter.q = 1_000;
        let px = Px(900_000);
        for (side, sign) in [(Side::Bid, 1), (Side::Ask, -1)] {
            quoter.position = sign * 2_900;
            assert_eq!(quoter.quote_size(side, px), Some(Sz(100)));
            quoter.position = sign * 2_999;
            assert_eq!(quoter.quote_size(side, px), None);
            quoter.position = -sign * 3_000;
            assert_eq!(quoter.quote_size(side, px), Some(Sz(1_000)));
        }
    }
}
