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
    /// Profit in basis points of notional.
    pub fn bps(&self) -> f64 {
        if self.notional > 0.0 {
            self.pnl / self.notional * 1e4
        } else {
            0.0
        }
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
    /// directions, so this removes it to first order.
    pub fn side_balanced_bps(&self, h: usize) -> f64 {
        f64::midpoint(self.by_side[0][h].bps(), self.by_side[1][h].bps())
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
}
