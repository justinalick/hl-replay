//! Cancels-before-takers study (DESIGN.md D6, ROADMAP.md M3).
//!
//! Question: what is Hyperliquid's rule that cancels run before takers in
//! the same batch worth to a resting maker?
//!
//! Method. For every historical user cancel of a resting order, a virtual
//! twin takes the order's exact queue position and size at the moment of
//! the cancel. In the counterfactual the cancel loses its priority and runs
//! among the batch's takers instead of before them, so the twin stays on the
//! book for part of the taker phase and collects the fills the order would
//! have received (same [`Queue`] model as the simulator). Two arms bound the
//! unknown arrival order:
//!
//! - **after all takers**: the cancel runs after every taker in its batch
//!   (upper bound on exposure);
//! - **random position**: the cancel runs at a uniformly drawn point among
//!   the batch's taker events (a deterministic hash of the oid), a proxy for
//!   arrival order.
//!
//! Each arm evaluates one cancel at a time, holding the others fixed: the
//! value of the rule to one maker. A third arm, **joint**, moves every
//! cancel in a batch at once and shares each trade among the twins in
//! price-time priority, so its totals are the value to makers as a group
//! and cannot exceed the traded size.
//!
//! Each avoided fill is marked to the mid at several horizons after it.
//! Maker profit per fill is `size * (mid - px)` for a bid and
//! `size * (px - mid)` for an ask; the rule's value is minus the sum. The
//! same markouts on the fills that did happen give a baseline.
//!
//! Held fixed in both arms: historical flow (no market impact), ALO adds
//! before cancels, and every other cancel (each cancel is evaluated alone).

use rustc_hash::FxHashSet;

use crate::book::Book;
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::num::{Px, Scale};
use crate::replay::{Batch, Block, Observer, Replay, ReplayConfig, ReplayError};
use crate::sim::Queue;

/// Markouts at one horizon.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Markout {
    /// Fills with a mid at this horizon (later fills run past the data).
    pub fills: u64,
    /// Notional of those fills, quote currency.
    pub notional: f64,
    /// Maker profit of those fills against the mid, quote currency.
    pub pnl: f64,
}

impl Markout {
    /// Profit in basis points of notional. `None` when no fill has a mid at
    /// this horizon: there is nothing to average, and zero would read as a
    /// measured value.
    pub fn bps(&self) -> Option<f64> {
        (self.notional > 0.0).then(|| self.pnl / self.notional * 1e4)
    }
}

/// Fills of one arm.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Arm {
    /// Orders with at least one fill.
    pub orders: u64,
    /// Fills.
    pub fills: u64,
    /// Filled size, coin units.
    pub size: f64,
    /// Filled notional, quote currency.
    pub notional: f64,
    /// Markouts, one per horizon.
    pub markouts: Vec<Markout>,
    /// Markouts of bid fills and ask fills, one per horizon.
    pub by_side: [Vec<Markout>; 2],
}

impl Arm {
    /// Markout at horizon `h` in bps, averaged over the bid and ask sides
    /// with equal weight. Price drift moves the two sides in opposite
    /// directions, so this removes it to first order. `None` unless both
    /// sides have a fill at the horizon.
    pub fn side_balanced_bps(&self, h: usize) -> Option<f64> {
        Some(f64::midpoint(
            self.by_side[0][h].bps()?,
            self.by_side[1][h].bps()?,
        ))
    }
}

/// Study output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Horizons in ns; 0 means the end of the fill's block.
    pub horizons_ns: Vec<u64>,
    /// First and last event time.
    pub window_ns: (u64, u64),
    /// Blocks replayed.
    pub blocks: u64,
    /// Batches in those blocks (see [`crate::replay::Batch`]).
    pub batches: u64,
    /// User cancels of orders with size left.
    pub cancels: u64,
    /// Of those, cancels in batches with at least one taker event.
    pub cancels_with_takers: u64,
    /// Counterfactual: cancel after every taker in its batch.
    pub after_all: Arm,
    /// Counterfactual: cancel at a random point among the batch's takers.
    pub random: Arm,
    /// Fills that did happen, for comparison.
    pub baseline: Arm,
    /// Counterfactual for all makers at once: every cancel after every
    /// taker in its batch, trades shared among the twins by priority.
    pub after_all_joint: Arm,
    /// Trades behind a twin that the queue model could not explain. Zero
    /// under strict FIFO.
    pub anomalies: u64,
    /// Mid price after the first and the last block, quote currency.
    pub mid_first_last: (f64, f64),
}

/// Default horizons: end of block, 1 s, 10 s, 60 s.
pub const DEFAULT_HORIZONS_NS: [u64; 4] = [0, 1_000_000_000, 10_000_000_000, 60_000_000_000];

#[derive(Clone, Copy, Debug)]
struct Fill {
    side: Side,
    px: Px,
    lots: u64,
    ts_ns: u64,
    block: u64,
    /// Bit 0: after-all arm, bit 1: random arm, bit 2: baseline, bit 3:
    /// joint after-all arm.
    arms: u8,
    /// Order key, to count orders per arm.
    key: u64,
}

struct Twin {
    q: Queue,
    cutoff: usize,
    key: u64,
}

#[derive(Default)]
struct State {
    batch: Option<Batch>,
    pos: usize,
    twins: Vec<Twin>,
    fills: Vec<Fill>,
    mids: Vec<(u64, Option<f64>)>,
    batches: u64,
    cancels: u64,
    cancels_with_takers: u64,
    anomalies: u64,
}

fn mix(mut x: u64) -> u64 {
    // splitmix64 finalizer
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[allow(clippy::cast_precision_loss)]
fn mid(book: &Book) -> Option<f64> {
    Some(f64::midpoint(
        book.best_bid()?.0 as f64,
        book.best_ask()?.0 as f64,
    ))
}

impl State {
    /// Joint counterfactual: every twin in the batch stays at once, so a
    /// trade is shared among them in price-time priority (better price
    /// first, then lower oid, which is queue order for orders added in the
    /// data) instead of each twin claiming all of it.
    fn allocate_jointly(&mut self, e: &Event, block: u64, claims: &mut [(usize, u64)]) {
        let mut pool = match e.kind {
            EventKind::Fill { before, after } => before.0 - after.0,
            // A taker that came to rest through the twins' prices: the size
            // it rests with is all it has left to trade.
            EventKind::Add { sz, .. } => sz.0,
            // Owed size released by a match-time cancel: not shared.
            _ => u64::MAX,
        };
        let twins = &self.twins;
        claims.sort_by_key(|&(i, _)| {
            let q = &twins[i].q;
            let px = match q.side() {
                Side::Bid => -q.px().0,
                Side::Ask => q.px().0,
            };
            (px, twins[i].key)
        });
        for &(i, lots) in claims.iter() {
            let got = lots.min(pool);
            if got == 0 {
                break;
            }
            pool -= got;
            let t = &self.twins[i];
            self.fills.push(Fill {
                side: t.q.side(),
                px: t.q.px(),
                lots: got,
                ts_ns: e.ts_ns,
                block,
                arms: 8,
                key: t.key,
            });
        }
    }
}

impl Observer for State {
    fn on_phase(&mut self, _book: &Book, b: &Batch, phase: Class) {
        if phase == Class::ORDER[0] {
            self.batch = Some(*b);
            self.pos = b.start;
        }
    }

    fn on_event(&mut self, book: &Book, e: &Event) {
        let b = self.batch.expect("on_phase runs first");
        let mut claims = Vec::new();
        for (i, t) in self.twins.iter_mut().enumerate() {
            let lots = t.q.on_event(book, e);
            if lots > 0 {
                let random = if self.pos < t.cutoff { 2 } else { 0 };
                self.fills.push(Fill {
                    side: t.q.side(),
                    px: t.q.px(),
                    lots,
                    ts_ns: e.ts_ns,
                    block: b.block,
                    arms: 1 | random,
                    key: t.key,
                });
                claims.push((i, lots));
            }
        }
        if !claims.is_empty() {
            self.allocate_jointly(e, b.block, &mut claims);
        }
        match e.kind {
            EventKind::Fill { before, after } => self.fills.push(Fill {
                side: e.side,
                px: e.px,
                lots: before.0 - after.0,
                ts_ns: e.ts_ns,
                block: b.block,
                arms: 4,
                key: e.oid,
            }),
            EventKind::Remove {
                reason: RemoveReason::Cancel,
            } if e.class == Class::Cancel => {
                if let Some(sz) = book.size_of(e.oid).filter(|s| s.0 > 0) {
                    self.cancels += 1;
                    let takers = b.end - b.cancel_end;
                    if takers > 0 {
                        self.cancels_with_takers += 1;
                        let (_, q) = Queue::in_place_of(book, e.oid, sz).expect("order rests");
                        let draw =
                            usize::try_from(mix(e.oid) % (takers as u64 + 1)).expect("fits usize");
                        self.twins.push(Twin {
                            q,
                            cutoff: b.cancel_end + draw,
                            key: e.oid,
                        });
                    }
                }
            }
            _ => {}
        }
        self.pos += 1;
    }

    fn on_batch_end(&mut self, _book: &Book, _b: &Batch) {
        for t in &mut self.twins {
            t.q.end_block();
            self.anomalies += t.q.anomalies();
        }
        self.twins.clear();
        self.batches += 1;
    }

    fn on_block_end(&mut self, book: &Book, b: &Block) {
        self.mids.push((b.ts_ns, mid(book)));
    }
}

/// Run the study over a reconciled replay.
///
/// # Errors
///
/// Returns [`ReplayError`] on a gap or an event the book rejects; run reconciliation
/// first.
pub fn cancels_before_takers(
    book: Book,
    events: &[Event],
    scale: Scale,
    horizons_ns: &[u64],
) -> Result<Report, ReplayError> {
    let mut replay = Replay::new(book, events, ReplayConfig::default());
    let mut st = State::default();
    while let Some(b) = replay.step_observed(&mut st) {
        b?;
    }
    let mut r = Report {
        horizons_ns: horizons_ns.to_vec(),
        window_ns: (
            events.first().map_or(0, |e| e.ts_ns),
            events.last().map_or(0, |e| e.ts_ns),
        ),
        blocks: replay.blocks_done(),
        batches: st.batches,
        cancels: st.cancels,
        cancels_with_takers: st.cancels_with_takers,
        anomalies: st.anomalies,
        ..Report::default()
    };
    let px_div = 10f64.powi(i32::try_from(scale.px_decimals).unwrap_or(0));
    let mids = st.mids.iter().filter_map(|&(_, m)| m);
    r.mid_first_last = (
        mids.clone().next().unwrap_or(0.0) / px_div,
        mids.clone().next_back().unwrap_or(0.0) / px_div,
    );
    let sz_div = 10f64.powi(i32::try_from(scale.sz_decimals).unwrap_or(0));
    let mut arms: [Arm; 4] = Default::default();
    let mut seen: [FxHashSet<u64>; 4] = Default::default();
    for a in &mut arms {
        a.markouts = vec![Markout::default(); horizons_ns.len()];
        a.by_side = [a.markouts.clone(), a.markouts.clone()];
    }
    for f in &st.fills {
        #[allow(clippy::cast_precision_loss)]
        let (size, px) = (f.lots as f64 / sz_div, f.px.0 as f64);
        let notional = size * px / px_div;
        for (i, a) in arms.iter_mut().enumerate() {
            if f.arms & (1 << i) == 0 {
                continue;
            }
            a.fills += 1;
            a.size += size;
            a.notional += notional;
            if seen[i].insert(f.key) {
                a.orders += 1;
            }
            let side_ix = usize::from(f.side == Side::Ask);
            for (k, &h) in horizons_ns.iter().enumerate() {
                let at = if h == 0 {
                    usize::try_from(f.block).ok().and_then(|i| st.mids.get(i))
                } else {
                    let i = st.mids.partition_point(|&(t, _)| t < f.ts_ns + h);
                    st.mids.get(i)
                };
                let Some(&(_, Some(mid))) = at else {
                    continue;
                };
                let edge = match f.side {
                    Side::Bid => mid - px,
                    Side::Ask => px - mid,
                };
                for m in [&mut a.markouts[k], &mut a.by_side[side_ix][k]] {
                    m.fills += 1;
                    m.notional += notional;
                    m.pnl += size * edge / px_div;
                }
            }
        }
    }
    let [after_all, random, baseline, joint] = arms;
    r.after_all = after_all;
    r.random = random;
    r.baseline = baseline;
    r.after_all_joint = joint;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::num::Sz;

    /// One second in ns.
    const S: u64 = 1_000_000_000;

    fn ev(
        seq: u64,
        ts: u64,
        oid: u64,
        side: Side,
        px: i64,
        kind: EventKind,
        class: Class,
    ) -> Event {
        Event {
            ts_ns: ts,
            block: None,
            seq,
            oid,
            side,
            px: Px(px),
            kind,
            class,
        }
    }

    fn add(seq: u64, ts: u64, oid: u64, side: Side, px: i64, sz: u64) -> Event {
        let k = EventKind::Add {
            sz: Sz(sz),
            insert_before: None,
        };
        ev(seq, ts, oid, side, px, k, Class::Maker)
    }

    #[test]
    fn a_cancel_that_races_a_sweep_is_marked_to_the_later_mid() {
        let scale = Scale::perp(5); // 1 price decimal, 5 size decimals
        let sell = |seq, oid, px, before, after| {
            let k = EventKind::Fill {
                before: Sz(before),
                after: Sz(after),
            };
            ev(seq, 10, oid, Side::Bid, px, k, Class::Taker)
        };
        let events = [
            add(0, 0, 1, Side::Bid, 1000, 100_000), // bid 100.0, 1 coin: canceled
            add(1, 0, 2, Side::Bid, 990, 100_000),  // bid 99.0, 1 coin
            add(2, 0, 3, Side::Ask, 1010, 100_000), // ask 101.0
            // Batch at t=10: the bid at 100.0 cancels, then a sell sweeps 99.0.
            ev(
                3,
                10,
                1,
                Side::Bid,
                1000,
                EventKind::Remove {
                    reason: RemoveReason::Cancel,
                },
                Class::Cancel,
            ),
            sell(4, 2, 990, 100_000, 50_000),
        ];
        let r = cancels_before_takers(Book::default(), &events, scale, &[0]).unwrap();
        assert_eq!((r.cancels, r.cancels_with_takers), (1, 1));
        // Without priority the canceled bid at 100.0 is traded through.
        assert_eq!(r.after_all.fills, 1);
        assert!((r.after_all.size - 0.5).abs() < 1e-12);
        // Mid after the batch: (99.0 + 101.0) / 2 = 100.0, so the fill at
        // 100.0 marks to zero; the historical fill at 99.0 earns 1.0 * 0.5.
        assert!(r.after_all.markouts[0].pnl.abs() < 1e-12);
        assert!((r.baseline.markouts[0].pnl - 0.5).abs() < 1e-12);
        assert!((r.after_all_joint.size - r.after_all.size).abs() < 1e-12);
    }

    fn close(got: f64, want: f64) -> bool {
        (got - want).abs() < 1e-9
    }

    /// A buy that is not post-only arrives after two asks at 100.0 were
    /// canceled in its block, finds nothing at or below its limit of 100.2
    /// and rests there with 0.6 coins. Had the cancels run after it, it
    /// would have bought from the canceled asks before resting.
    #[test]
    fn a_taker_that_rests_where_the_canceled_orders_were_fills_them() {
        let scale = Scale::perp(5);
        let cancel = |seq, oid| {
            let k = EventKind::Remove {
                reason: RemoveReason::Cancel,
            };
            ev(seq, 10, oid, Side::Ask, 1000, k, Class::Cancel)
        };
        let rests = EventKind::Add {
            sz: Sz(60_000),
            insert_before: None,
        };
        let events = [
            add(0, 0, 1, Side::Ask, 1000, 50_000),  // ask 100.0, 0.5 coins
            add(1, 0, 2, Side::Ask, 1000, 50_000),  // behind it, 0.5 coins
            add(2, 0, 3, Side::Ask, 1005, 100_000), // ask 100.5
            add(3, 0, 4, Side::Bid, 990, 100_000),  // bid 99.0
            cancel(4, 1),
            cancel(5, 2),
            ev(6, 10, 5, Side::Bid, 1002, rests, Class::Taker),
        ];
        let r = cancels_before_takers(Book::default(), &events, scale, &[0]).unwrap();
        assert_eq!((r.cancels, r.cancels_with_takers, r.anomalies), (2, 2, 0));
        assert_eq!(r.baseline.fills, 0, "nothing traded in the data");
        // One cancel moved at a time: each ask alone sells its 0.5 coins.
        assert_eq!((r.after_all.orders, r.after_all.fills), (2, 2));
        assert!(close(r.after_all.size, 1.0));
        // Both moved at once: the buy has 0.6 coins to trade, so the ask
        // first in the queue sells 0.5 and the one behind it 0.1.
        let joint = &r.after_all_joint;
        assert_eq!((joint.orders, joint.fills), (2, 2));
        assert!(close(joint.size, 0.6) && close(joint.notional, 60.0));
        // They sell at their own price, 100.0. The block ends with the bid
        // at 100.2 and the ask at 100.5, a mid of 100.35: 0.6 * -0.35.
        assert!(close(joint.markouts[0].pnl, -0.21));
    }

    #[test]
    fn bps_is_profit_per_notional_in_basis_points() {
        let m = |notional, pnl| Markout {
            fills: 1,
            notional,
            pnl,
        };
        // 30 earned on 200,000 traded is 1.5 parts in 10,000.
        assert!(close(m(200_000.0, 30.0).bps().unwrap(), 1.5));
        assert!(close(m(50_000.0, -10.0).bps().unwrap(), -2.0));
        assert_eq!(Markout::default().bps(), None, "no fills, no average");
    }

    #[test]
    fn side_balanced_bps_weights_the_two_sides_equally() {
        let m = |notional, pnl| Markout {
            fills: 1,
            notional,
            pnl,
        };
        // Bids: +3 bps on 1,000,000. Asks: -1 bps on 100,000.
        let (bid, ask) = (m(1_000_000.0, 300.0), m(100_000.0, -10.0));
        let both = m(1_100_000.0, 290.0);
        let arm = Arm {
            markouts: vec![both, bid],
            by_side: [vec![bid, bid], vec![ask, Markout::default()]],
            ..Arm::default()
        };
        // Pooled, the larger bid side dominates: 290 / 1,100,000.
        assert!(close(arm.markouts[0].bps().unwrap(), 2.636_363_636_363_636));
        // Balanced: (3 - 1) / 2.
        assert!(close(arm.side_balanced_bps(0).unwrap(), 1.0));
        assert_eq!(arm.side_balanced_bps(1), None, "no ask fills at horizon 1");
    }

    /// Every markout of a five-block stream, worked by hand. Prices have
    /// one decimal and sizes five, so `Px(1000)` is 100.0 and `Sz(100_000)`
    /// is one coin. The mid after each block:
    ///
    /// | block | time | what happens | best bid | best ask | mid |
    /// |---|---|---|---|---|---|
    /// | 0 | 0 s | bid 100.0, asks 100.8, 101.0 and 102.0 rest | 100.0 | 100.8 | 100.4 |
    /// | 1 | 1 s | a sell takes 0.4 of the bid at 100.0 | 100.0 | 100.8 | 100.4 |
    /// | 2 | 2 s | the ask at 100.8 cancels, a buy takes all of 101.0 | 100.0 | 102.0 | 101.0 |
    /// | 3 | 3 s | a bid rests at 101.0 | 101.0 | 102.0 | 101.5 |
    /// | 4 | 12 s | an ask rests at 101.5 | 101.0 | 101.5 | 101.25 |
    #[test]
    #[allow(clippy::too_many_lines)]
    fn markouts_match_a_hand_computed_stream() {
        let scale = Scale::perp(5);
        let fill = |seq, ts, oid, side, px, before, after| {
            let k = EventKind::Fill {
                before: Sz(before),
                after: Sz(after),
            };
            ev(seq, ts, oid, side, px, k, Class::Taker)
        };
        let gone = |seq, ts, oid, side, px, reason, class| {
            ev(seq, ts, oid, side, px, EventKind::Remove { reason }, class)
        };
        let events = [
            add(0, 0, 1, Side::Bid, 1000, 100_000),
            add(1, 0, 2, Side::Ask, 1010, 100_000),
            add(2, 0, 4, Side::Ask, 1020, 100_000),
            add(3, 0, 7, Side::Ask, 1008, 50_000),
            fill(4, S, 1, Side::Bid, 1000, 100_000, 60_000),
            gone(
                5,
                2 * S,
                7,
                Side::Ask,
                1008,
                RemoveReason::Cancel,
                Class::Cancel,
            ),
            fill(6, 2 * S, 2, Side::Ask, 1010, 100_000, 0),
            gone(
                7,
                2 * S,
                2,
                Side::Ask,
                1010,
                RemoveReason::Fill,
                Class::Taker,
            ),
            add(8, 3 * S, 5, Side::Bid, 1010, 100_000),
            add(9, 12 * S, 6, Side::Ask, 1015, 100_000),
        ];
        let r =
            cancels_before_takers(Book::default(), &events, scale, &DEFAULT_HORIZONS_NS).unwrap();
        assert_eq!((r.blocks, r.batches, r.anomalies), (5, 5, 0));
        assert_eq!((r.cancels, r.cancels_with_takers), (1, 1));
        assert_eq!(r.horizons_ns, DEFAULT_HORIZONS_NS);
        assert_eq!(r.window_ns, (0, 12 * S));
        assert!(close(r.mid_first_last.0, 100.4) && close(r.mid_first_last.1, 101.25));

        // Fills that happened. A: bid, 0.4 at 100.0 (notional 40), block 1.
        // B: ask, 1.0 at 101.0 (notional 101), block 2.
        let b = &r.baseline;
        assert_eq!((b.orders, b.fills), (2, 2));
        assert!(close(b.size, 1.4) && close(b.notional, 141.0));
        // (fills with a mid, notional, profit) per horizon.
        let got = |m: &[Markout]| -> Vec<(u64, f64, f64)> {
            m.iter().map(|m| (m.fills, m.notional, m.pnl)).collect()
        };
        let same = |got: &[(u64, f64, f64)], want: &[(u64, f64, f64)]| {
            got.len() == want.len()
                && got
                    .iter()
                    .zip(want)
                    .all(|(g, w)| g.0 == w.0 && close(g.1, w.1) && close(g.2, w.2))
        };
        // A, a bid, earns mid - 100.0 per coin on 0.4 coins:
        //   block end (mid 100.4): 0.4 * 0.4 = 0.16
        //   1 s later, first block at or after 2 s (mid 101.0): 0.4 * 1.0 = 0.4
        //   10 s later, first block at or after 11 s (mid 101.25): 0.4 * 1.25 = 0.5
        //   60 s later: past the data, not counted.
        let bids = [
            (1, 40.0, 0.16),
            (1, 40.0, 0.4),
            (1, 40.0, 0.5),
            (0, 0.0, 0.0),
        ];
        // B, an ask, earns 101.0 - mid per coin on 1 coin:
        //   block end (mid 101.0): 0
        //   1 s later, first block at or after 3 s (mid 101.5): -0.5
        //   10 s later, the block at exactly 12 s (mid 101.25): -0.25
        let asks = [
            (1, 101.0, 0.0),
            (1, 101.0, -0.5),
            (1, 101.0, -0.25),
            (0, 0.0, 0.0),
        ];
        let all = [
            (2, 141.0, 0.16),
            (2, 141.0, -0.1),
            (2, 141.0, 0.25),
            (0, 0.0, 0.0),
        ];
        assert!(same(&got(&b.by_side[0]), &bids), "{:?}", b.by_side[0]);
        assert!(same(&got(&b.by_side[1]), &asks), "{:?}", b.by_side[1]);
        assert!(same(&got(&b.markouts), &all), "{:?}", b.markouts);
        // At 1 s: pooled -0.1 / 141 = -7.09 bps. By side: +0.4 / 40 = +100
        // bps and -0.5 / 101 = -49.50 bps, so balanced +25.25 bps.
        assert!(close(b.markouts[1].bps().unwrap(), -0.1 / 141.0 * 1e4));
        let balanced = f64::midpoint(100.0, -0.5 / 101.0 * 1e4);
        assert!(close(b.side_balanced_bps(1).unwrap(), balanced));
        assert!((balanced - 25.2475).abs() < 1e-4);
        assert_eq!(b.markouts[3].bps(), None);
        assert_eq!(b.side_balanced_bps(3), None);

        // The canceled ask: 0.5 at 100.8 (notional 50.4). Without priority
        // the buy that pays 101.0 in its block takes it first. It earns
        // 100.8 - mid per coin on 0.5 coins:
        //   block end (mid 101.0): 0.5 * -0.2 = -0.1
        //   1 s later (mid 101.5): 0.5 * -0.7 = -0.35
        //   10 s later (mid 101.25): 0.5 * -0.45 = -0.225
        let twin = [
            (1, 50.4, -0.1),
            (1, 50.4, -0.35),
            (1, 50.4, -0.225),
            (0, 0.0, 0.0),
        ];
        for a in [&r.after_all, &r.after_all_joint] {
            assert_eq!((a.orders, a.fills), (1, 1));
            assert!(close(a.size, 0.5) && close(a.notional, 50.4));
            assert!(same(&got(&a.markouts), &twin), "{:?}", a.markouts);
            assert!(same(&got(&a.by_side[1]), &twin));
            assert!(same(&got(&a.by_side[0]), &[(0, 0.0, 0.0); 4]));
            assert!(close(a.markouts[1].bps().unwrap(), -0.35 / 50.4 * 1e4));
            assert_eq!(a.side_balanced_bps(1), None, "no bid fills");
        }
    }

    /// The random arm keeps the twin on the book for a drawn number of the
    /// batch's taker events, from none of them to all of them.
    #[test]
    fn the_random_arm_cancels_after_a_drawn_number_of_takers() {
        let scale = Scale::perp(5);
        // Three sells of 0.1 coin each walk through the bid at 99.0. The
        // canceled bid rests at 100.0, so each sell trades through it.
        let run = |oid: u64| {
            let sell = |seq, before: u64| {
                let k = EventKind::Fill {
                    before: Sz(before),
                    after: Sz(before - 10_000),
                };
                ev(seq, 10, 1, Side::Bid, 990, k, Class::Taker)
            };
            let events = [
                add(0, 0, 1, Side::Bid, 990, 100_000),
                add(1, 0, oid, Side::Bid, 1000, 100_000),
                add(2, 0, 2, Side::Ask, 1010, 100_000),
                ev(
                    3,
                    10,
                    oid,
                    Side::Bid,
                    1000,
                    EventKind::Remove {
                        reason: RemoveReason::Cancel,
                    },
                    Class::Cancel,
                ),
                sell(4, 100_000),
                sell(5, 90_000),
                sell(6, 80_000),
            ];
            let r = cancels_before_takers(Book::default(), &events, scale, &[0]).unwrap();
            assert_eq!(r.after_all.fills, 3, "after all takers: every sell");
            r.random.fills
        };
        // The draw is `mix(oid) % 4`: the takers the cancel runs after.
        let mut seen = [false; 4];
        for oid in 100..200 {
            let draw = mix(oid) % 4;
            assert_eq!(run(oid), draw, "oid {oid}");
            seen[usize::try_from(draw).unwrap()] = true;
        }
        assert_eq!(seen, [true; 4], "every draw from 0 to 3 occurs");
    }

    /// A user cancel of the resting order `oid`.
    fn cancel(seq: u64, ts: u64, oid: u64, side: Side, px: i64) -> Event {
        let k = EventKind::Remove {
            reason: RemoveReason::Cancel,
        };
        ev(seq, ts, oid, side, px, k, Class::Cancel)
    }

    /// A taker trades `before - after` lots against the resting order `oid`.
    fn trade(seq: u64, ts: u64, oid: u64, side: Side, px: i64, before: u64, after: u64) -> Event {
        let k = EventKind::Fill {
            before: Sz(before),
            after: Sz(after),
        };
        ev(seq, ts, oid, side, px, k, Class::Taker)
    }

    fn study(events: &[Event], horizons_ns: &[u64]) -> Report {
        cancels_before_takers(Book::default(), events, Scale::perp(5), horizons_ns).unwrap()
    }

    /// The random arm draws from the finalizer of splitmix64. That
    /// generator is a counter that steps by 0x9e3779b97f4a7c15, put through
    /// `mix`; its first three outputs for seed 0 are published with it.
    #[test]
    fn mix_gives_the_published_splitmix64_outputs() {
        const STEP: u64 = 0x9e37_79b9_7f4a_7c15;
        let out: Vec<u64> = (1..=3).map(|i| mix(STEP.wrapping_mul(i))).collect();
        let want = [
            0xe220_a839_7b1d_cdaf,
            0x6e78_9e6a_a1b9_65f4,
            0x06c4_5d18_8009_454f,
        ];
        assert_eq!(out, want);
        assert_eq!((mix(0), mix(1)), (0, 0x5692_161d_100b_05e5));
    }

    /// Two canceled orders that one taker would have traded through. Each
    /// alone would fill its whole 0.5 coins. Together they share the 0.6
    /// coins that traded, the better price first.
    #[test]
    fn twins_share_a_trade_best_price_first() {
        // The canceled orders rest at `pxs` (the older one first), the
        // taker trades 0.6 coins with an order at `traded`.
        let run = |side: Side, pxs: [i64; 2], traded: i64, far: (Side, i64)| {
            let events = [
                add(0, 0, 1, side, pxs[0], 50_000),
                add(1, 0, 2, side, pxs[1], 50_000),
                add(2, 0, 3, side, traded, 100_000),
                add(3, 0, 4, far.0, far.1, 100_000),
                cancel(4, 10, 1, side, pxs[0]),
                cancel(5, 10, 2, side, pxs[1]),
                trade(6, 10, 3, side, traded, 100_000, 40_000),
            ];
            let r = study(&events, &[0]);
            assert_eq!((r.cancels, r.cancels_with_takers, r.anomalies), (2, 2, 0));
            for a in [&r.after_all, &r.after_all_joint] {
                assert_eq!((a.orders, a.fills), (2, 2));
            }
            assert!(close(r.after_all.size, 1.0), "{}", r.after_all.size);
            let joint = r.after_all_joint;
            assert!(close(joint.size, 0.6), "{}", joint.size);
            joint.notional
        };
        let ask = (Side::Ask, 1010);
        // Both bids at 100.0: 0.6 coins at 100.0.
        let same_px = run(Side::Bid, [1000, 1000], 990, ask);
        assert!(close(same_px, 60.0), "{same_px}");
        // The older bid at 99.5, the newer at 100.0: the bid at 100.0 sells
        // its 0.5 coins first and the one at 99.5 gets the last 0.1.
        let bids = run(Side::Bid, [995, 1000], 990, ask);
        assert!(close(bids, 0.5 * 100.0 + 0.1 * 99.5), "{bids}");
        // Asks at 100.5 and 100.0, a buy that pays 101.0: the ask at 100.0
        // is first.
        let asks = run(Side::Ask, [1005, 1000], 1010, (Side::Bid, 990));
        assert!(close(asks, 0.5 * 100.0 + 0.1 * 100.5), "{asks}");
    }

    /// The cancel half of a modify runs with the order that replaces it,
    /// and a scheduled cancel is run by the exchange at the head of the
    /// block. Neither is a cancel that the rule put ahead of the takers.
    #[test]
    fn only_a_cancel_in_the_cancel_phase_gets_a_twin() {
        let run = |class: Class| {
            let mut gone = cancel(3, 10, 1, Side::Bid, 1000);
            gone.class = class;
            let events = [
                add(0, 0, 1, Side::Bid, 1000, 100_000),
                add(1, 0, 2, Side::Bid, 990, 100_000),
                add(2, 0, 3, Side::Ask, 1010, 100_000),
                gone,
                trade(4, 10, 2, Side::Bid, 990, 100_000, 50_000),
            ];
            let r = study(&events, &[0]);
            (r.cancels, r.cancels_with_takers, r.after_all.fills)
        };
        assert_eq!(run(Class::Cancel), (1, 1, 1), "a user cancel");
        assert_eq!(run(Class::Lead), (0, 0, 0), "a scheduled cancel");
        assert_eq!(run(Class::Maker), (0, 0, 0), "modify to a post-only order");
        assert_eq!(run(Class::Taker), (0, 0, 0), "modify to a GTC or IOC order");
    }

    /// An order that a trade emptied has nothing left for a taker.
    #[test]
    fn a_cancel_of_an_emptied_order_is_not_counted() {
        let events = [
            add(0, 0, 1, Side::Bid, 1000, 100_000),
            add(1, 0, 2, Side::Bid, 990, 100_000),
            add(2, 0, 3, Side::Ask, 1010, 100_000),
            trade(3, 10, 1, Side::Bid, 1000, 100_000, 0),
            cancel(4, 20, 1, Side::Bid, 1000),
            trade(5, 20, 2, Side::Bid, 990, 100_000, 50_000),
        ];
        let r = study(&events, &[0]);
        assert_eq!((r.cancels, r.cancels_with_takers), (0, 0));
        assert_eq!((r.after_all.fills, r.baseline.fills), (0, 2));
    }

    /// A cancel with no taker in its batch had nothing to run ahead of, and
    /// a twin does not outlive its batch.
    #[test]
    fn a_twin_lives_in_a_batch_with_takers_and_no_longer() {
        let events = [
            add(0, 0, 1, Side::Bid, 1000, 100_000),
            add(1, 0, 2, Side::Bid, 1000, 100_000),
            add(2, 0, 3, Side::Bid, 990, 100_000),
            add(3, 0, 4, Side::Ask, 1010, 100_000),
            // Alone in its batch.
            cancel(4, 10, 1, Side::Bid, 1000),
            // With a sell of 0.2 coins at 99.0 in its batch, then a sell of
            // 0.3 coins in the next block.
            cancel(5, 20, 2, Side::Bid, 1000),
            trade(6, 20, 3, Side::Bid, 990, 100_000, 80_000),
            trade(7, 30, 3, Side::Bid, 990, 80_000, 50_000),
        ];
        let r = study(&events, &[0]);
        assert_eq!((r.cancels, r.cancels_with_takers), (2, 1));
        assert_eq!((r.after_all.orders, r.after_all.fills), (1, 1));
        assert!(close(r.after_all.size, 0.2), "{}", r.after_all.size);
    }

    /// A trade on an order behind the canceled one, while an order ahead of
    /// it keeps its size and no match-time cancel clears it, cannot happen
    /// under price-time priority.
    #[test]
    fn a_trade_behind_a_twin_with_size_still_ahead_is_an_anomaly() {
        let events = [
            add(0, 0, 1, Side::Bid, 1000, 100_000), // first in the queue
            add(1, 0, 2, Side::Bid, 1000, 100_000), // canceled
            add(2, 0, 3, Side::Bid, 1000, 100_000), // last in the queue
            add(3, 0, 4, Side::Ask, 1010, 100_000),
            cancel(4, 10, 2, Side::Bid, 1000),
            trade(5, 10, 3, Side::Bid, 1000, 100_000, 50_000),
        ];
        let r = study(&events, &[0]);
        assert_eq!(r.anomalies, 1);
        assert_eq!((r.cancels, r.cancels_with_takers), (1, 1));
        assert_eq!(r.after_all.fills, 0);
    }
}
