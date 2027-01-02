//! Hypothetical orders on top of a historical replay (DESIGN.md section 7,
//! ROADMAP.md M3).
//!
//! By default the historical book is never changed by hypothetical orders
//! (no market impact); [`SimConfig::impact`] turns on a first-order impact
//! mode, described below. A hypothetical order is tracked by a [`Queue`]: the historical
//! orders resting ahead of it at its price. It fills in three cases: when
//! historical fills consume that queue and then reach orders behind it,
//! when historical fills print through its price, and when an order that
//! could take liquidity comes to rest on the other side at a price that
//! crosses it, because that order would have traded with it first. A
//! post-only order that rests at such a price fills nothing: Hyperliquid
//! would have rejected it. Cancels of orders ahead move the hypothetical
//! order up but never fill it.
//!
//! **Several orders at once** ([`Flow`]). The hypothetical orders of one
//! simulator share the market: each lot of historical flow (a trade, or
//! the resting size of a crossing taker) fills at most one resting
//! hypothetical order, in price then time priority, a paid post-only place
//! counted as in the real queue. A single order per side fills as if it
//! were alone. [`Flow::PerOrder`] fills each order on its own instead, for
//! many unrelated what-ifs in one run, as the held-out tests need. Orders
//! that take liquidity share nothing by default: each sees the whole
//! recorded book, so two takers can take the same resting size unless
//! impact mode is on.
//!
//! Latency is counted in blocks, the replay's time unit (DESIGN.md D3): an
//! action submitted after block `t` with latency `k` takes effect in block
//! `t + k`, so it never acts inside the block it reacted to. The data only
//! has the blocks that touch the coin, so `k` of them is at least `k` blocks
//! of the chain. The delay is one constant unless
//! [`Simulator::with_delays`] gives each kind of action its own, or draws
//! it from measured ones.
//!
//! Inside its block the action is placed by Hyperliquid's sort (DESIGN.md
//! S2): ALO orders after the batch's historical ALO adds, then cancels, then
//! GTC and IOC orders ahead of the batch's historical takers. Hypothetical
//! orders pay no priority fee, so from the fees' launch
//! ([`PRIORITY_FEES_LIVE_NS`]) GTC and IOC orders run after the batch's
//! historical takers instead when one of them paid a fee
//! ([`Simulator::with_paid_takers`]),
//! and for [`ALO_PRIORITY_WINDOW_NS`] after it rests, an add at the
//! order's level that paid a fee (node data marks it with `insertBefore`)
//! goes ahead of it, together with every order behind it that the add
//! skipped: those are younger than the order, so in the window too, and
//! were skipped because they paid at least as much. A payer the data never
//! shows skipping or being skipped stays behind, so this is a lower bound
//! on what goes ahead; [`Simulator::assume_window_adds_paid`] gives the
//! upper one. On Oxford data almost every block is one batch; on node data
//! about a quarter of blocks are several (2,138 of 8,259 on the public
//! fixture, which has no order statuses to label events by). In a block
//! with several, the action joins the last
//! one, the conservative choice: the data cannot say which batch it would
//! have been in, so it is never placed ahead of an event it could have been
//! behind.
//!
//! **Impact mode** ([`SimConfig::impact`], DESIGN.md section 7). A
//! hypothetical taker takes size from the historical orders it hits, in
//! queue order. When a historical taker crosses a hypothetical maker,
//! only its unfilled remainder rests. Every later event sees what is left: later
//! hypothetical takers, post-only cross checks, queue places, and
//! historical fills, which trade only what is left of their order (what
//! they cannot take is lost, not passed deeper: the taker's limit is not in
//! the data). Resting hypothetical orders share that flow as above. First
//! order only: no trader reacts, the
//! size an order behind ours is spared is not carried forward, and the
//! historical book the strategy reads is unchanged.

use std::collections::VecDeque;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::book::{Book, BookError};
use crate::delays::{self, Delays};
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::num::{Px, Scale, Sz};
use crate::price_index::PriceIndex;
use crate::replay::{Batch, Block, Observer, Replay, ReplayError};

/// Hyperliquid's post-only priority window: the tail of each level made of
/// orders placed in the last 400 ms is sorted by priority fee, highest
/// first ([priority fees](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/priority-fees),
/// "ALO priority"). A hypothetical order pays no fee, so any fee-paying
/// add at its level within this window goes ahead of it.
///
/// Real orders fit an age counted between block times cut to whole ms,
/// so an order can leave the tail up to 1 ms before it is 400 ms old
/// (`docs/fidelity-paid.md`).
pub const ALO_PRIORITY_WINDOW_NS: u64 = 400_000_000;

/// First whole millisecond outside the placement window. The end can
/// exceed the range of nanosecond timestamps, even when both inputs fit.
fn alo_window_end_ms(ts_ns: u64) -> u64 {
    ts_ns / 1_000_000 + ALO_PRIORITY_WINDOW_NS / 1_000_000
}

pub(crate) fn alo_window_open(placed: u64, now: u64) -> bool {
    now / 1_000_000 < alo_window_end_ms(placed)
}

/// Start of the UTC day order priority fees went live on mainnet,
/// 2026-04-13 (alpha launch; DESIGN.md D7 cites the secondary reports,
/// Hyperliquid's docs give no date). From this block time on, a
/// hypothetical IOC or GTC order, which pays no fee, runs after the
/// historical takers of a block where one paid
/// ([`Simulator::with_paid_takers`]; in every block if not given).
pub const PRIORITY_FEES_LIVE_NS: u64 = 1_776_038_400_000_000_000;

/// How much sooner an IOC order reaches the chain per unit of its priority
/// rate (10^-8 of filled notional): "approximately 45ms less end-to-end
/// latency per 1 bp of priority rate"
/// ([priority fees](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/priority-fees)).
const IOC_LEAD_NS_PER_RATE: u64 = 4_500;

/// The rate from which paying more buys no more time, 8 bps. IOC orders
/// from there up are sorted by rate among themselves, in 70 ms buckets
/// (same doc).
const IOC_LEAD_MAX_RATE: u64 = 80_000;

/// Block intervals averaged to turn an IOC order's time gain into blocks.
const INTERVALS: usize = 64;

/// How many blocks sooner than it would without a fee an IOC order paying
/// `rate` arrives, when the last block times were `times` (oldest first).
/// Only whole blocks count, so the gain is never overstated by the part of
/// an interval that is left. 0 without two block times.
pub(crate) fn ioc_lead_blocks(rate: u64, times: &VecDeque<u64>) -> u64 {
    let (Some(a), Some(b)) = (times.front(), times.back()) else {
        return 0;
    };
    let (span, n) = (b.saturating_sub(*a), times.len() as u64 - 1);
    // gain / (span / n), in integers. The gain is at most 360 ms.
    (rate.min(IOC_LEAD_MAX_RATE) * IOC_LEAD_NS_PER_RATE * n)
        .checked_div(span)
        .unwrap_or(0)
}

/// Remember a block's time for [`ioc_lead_blocks`].
pub(crate) fn note_block_time(times: &mut VecDeque<u64>, ts_ns: u64) {
    if times.len() > INTERVALS {
        times.pop_front();
    }
    times.push_back(ts_ns);
}

/// A historical taker order that paid a priority fee, as
/// [`Simulator::with_taker_priority`] takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RankedTaker {
    /// Block time, ns.
    pub ts_ns: u64,
    /// [`Event::seq`] of the last event the order caused.
    pub last_seq: u64,
    /// The rate it paid, in units of 10^-8 of filled notional; `None` when
    /// unknown, which counts as more than any other.
    pub rate: Option<u64>,
}

/// The event a hypothetical IOC order paying `rate` runs right after: the
/// last one caused by a taker of the block that paid at least as much, or
/// an unknown rate. `None` when it goes ahead of them all.
pub(crate) fn outranked_until(
    takers: impl IntoIterator<Item = (u64, Option<u64>)>,
    rate: u64,
) -> Option<u64> {
    takers
        .into_iter()
        .filter(|&(_, r)| r.is_none_or(|r| r >= rate))
        .map(|(seq, _)| seq)
        .max()
}

/// How many orders at the back of a level a new post-only order paying
/// `own` goes ahead of. `from_back` lists the level's orders from the last;
/// `young` says whether one was placed less than [`ALO_PRIORITY_WINDOW_NS`]
/// ago. The count stops at the first order that is not young or paid at
/// least `own`; an order missing from `rates` paid nothing.
pub(crate) fn outbid_tail(
    from_back: impl Iterator<Item = u64>,
    own: u64,
    young: impl Fn(u64) -> bool,
    rates: &FxHashMap<u64, u64>,
) -> usize {
    from_back
        .take_while(|&o| young(o) && rates.get(&o).copied().unwrap_or(0) < own)
        .count()
}

/// The historical queue in front of one virtual resting order.
#[derive(Clone, Debug)]
pub struct Queue {
    side: Side,
    px: Px,
    remaining: u64,
    ahead: u64,
    ahead_oids: FxHashSet<u64>,
    /// The historical order a twin stands in for ([`Self::in_place_of`]).
    own: Option<u64>,
    /// End of this order's post-only priority window in milliseconds
    /// ([`Self::placed_without_fee`]).
    tail_until_ms: Option<u64>,
    owed: u64,
    anomalies: u64,
    hidden: Option<u64>,
    /// Historical orders behind this one at its price, front first, with
    /// their sizes, kept only while the priority window is open: those a
    /// priority add skipped paid a fee too ([`Self::on_flow`]).
    behind: Vec<(u64, u64)>,
    /// Block times of the orders this one outbid ([`Self::jump`]) that are
    /// still behind it. They are older than this order, so their windows
    /// end first, and once one has, nothing goes ahead of it or of
    /// this order any more.
    outbid: Vec<(u64, u64)>,
    /// The hypothetical orders this one outbid ([`Self::went_ahead_of`]):
    /// for each, whether it has stopped resting and the end of its window in ms.
    /// One that still rests locks this order's place as those in `outbid`
    /// do.
    outbid_own: Vec<(Arc<AtomicBool>, u64)>,
    /// Set when this order stops resting, for the orders that outbid it.
    gone: Option<Arc<AtomicBool>>,
    /// Every add at this level inside the window goes ahead
    /// ([`Self::assume_window_adds_paid`]).
    all_paid: bool,
    /// This order's own post-only priority rate and the rates historical
    /// orders paid, by oid ([`Simulator::with_alo_priority`]).
    prio: Option<(u64, Arc<FxHashMap<u64, u64>>)>,
    /// Size this order went ahead of at placement by its rate.
    jumped: u64,
    /// Size that went ahead of this order after it rested, by priority.
    passed: u64,
}

impl Queue {
    /// A virtual order of `sz` joining the back of the level at `px` now.
    pub fn join_back(book: &Book, side: Side, px: Px, sz: Sz) -> Self {
        let (count, orders) = book.counted_level_orders(side, px);
        Self::from_counted_orders(side, px, sz, count, orders)
    }

    /// [`Self::join_back`] for an order that stands in for the historical
    /// order `hidden`: that order is never counted ahead, and its own events
    /// never move or fill this one, as if it had not been in the data.
    pub fn join_back_hiding(book: &Book, side: Side, px: Px, sz: Sz, hidden: u64) -> Self {
        let mut q = Self::from_orders(
            side,
            px,
            sz,
            book.iter_level_orders(side, px)
                .filter(|&(o, _)| o != hidden),
        );
        q.hidden = Some(hidden);
        q
    }

    /// A virtual order of `sz` taking the queue position of the resting
    /// historical order `oid` (used to ask "what if this order had stayed").
    /// `None` if `oid` is not resting.
    pub fn in_place_of(book: &Book, oid: u64, sz: Sz) -> Option<(Side, Self)> {
        let (side, px, _) = book.order(oid)?;
        let mut level = book.iter_level_orders(side, px);
        // take_while consumes the target itself, leaving just its successors.
        let ahead = level.by_ref().take_while(|&(o, _)| o != oid);
        let mut q = Self::from_orders(side, px, sz, ahead);
        q.own = Some(oid);
        q.behind = level.map(|(o, s)| (o, s.0)).collect();
        Some((side, q))
    }

    fn from_orders(side: Side, px: Px, sz: Sz, ahead: impl Iterator<Item = (u64, Sz)>) -> Self {
        // Filtered and partial queues may be much smaller than the level.
        Self::from_counted_orders(side, px, sz, 0, ahead)
    }

    fn from_counted_orders(
        side: Side,
        px: Px,
        sz: Sz,
        count: usize,
        ahead: impl Iterator<Item = (u64, Sz)>,
    ) -> Self {
        let mut q = Self {
            side,
            px,
            remaining: sz.0,
            ahead: 0,
            ahead_oids: FxHashSet::default(),
            own: None,
            tail_until_ms: None,
            owed: 0,
            anomalies: 0,
            hidden: None,
            behind: Vec::new(),
            outbid: Vec::new(),
            outbid_own: Vec::new(),
            gone: None,
            all_paid: false,
            prio: None,
            jumped: 0,
            passed: 0,
        };
        if count > 3 {
            q.ahead_oids.reserve(count);
        }
        for (oid, s) in ahead {
            q.ahead += s.0;
            q.ahead_oids.insert(oid);
        }
        q
    }

    /// Mark this order as placed at block time `ts_ns` with no priority
    /// fee. For [`ALO_PRIORITY_WINDOW_NS`] after that, a same-level add
    /// that carries `insertBefore` (so paid a fee, node data only) goes
    /// ahead of it, as Hyperliquid would sort it.
    #[must_use]
    pub fn placed_without_fee(mut self, ts_ns: u64) -> Self {
        self.tail_until_ms = Some(alo_window_end_ms(ts_ns));
        self
    }

    /// The pessimistic bound of the priority window: every add at this
    /// order's level inside its window is taken as having paid a fee and
    /// goes ahead of it, also when the data shows no `insertBefore` (a
    /// payer that found nothing to jump in the real queue leaves none).
    #[must_use]
    pub fn assume_window_adds_paid(mut self) -> Self {
        self.all_paid = true;
        self
    }

    /// Whether orders behind this one are still worth tracking: only
    /// while its priority window is open.
    fn tracks_behind(&mut self, ts_ns: u64) -> bool {
        let open = self.window_open(ts_ns);
        if !open && !self.behind.is_empty() {
            self.behind = Vec::new();
        }
        open
    }

    /// Hide the historical order `oid` from this queue: its events no
    /// longer move or fill it. Use it on a queue that does not count `oid`
    /// ahead, such as [`Self::in_place_of`] of `oid` itself (see also
    /// [`Self::join_back_hiding`]).
    pub fn hide(&mut self, oid: u64) {
        self.hidden = Some(oid);
    }

    /// Side of the virtual order.
    pub fn side(&self) -> Side {
        self.side
    }

    /// Price of the virtual order.
    pub fn px(&self) -> Px {
        self.px
    }

    /// Unfilled size.
    pub fn remaining(&self) -> Sz {
        Sz(self.remaining)
    }

    /// Historical size still ahead in the queue.
    pub fn ahead(&self) -> Sz {
        Sz(self.ahead)
    }

    /// Whether this historical order still stands ahead of the queue.
    pub(crate) fn has_ahead(&self, oid: u64) -> bool {
        self.remaining > 0 && self.ahead_oids.contains(&oid)
    }

    /// Size traded behind this order that waits for match-time cancels of
    /// the orders ahead (see [`Self::on_event`]).
    pub fn owed(&self) -> Sz {
        Sz(self.owed)
    }

    /// Blocks that ended with a trade behind this order still unexplained:
    /// size was ahead of it and no match-time cancel cleared it. Zero under
    /// strict FIFO; a nonzero count means the data broke the model.
    pub fn anomalies(&self) -> u64 {
        self.anomalies
    }

    /// Historical size this order went ahead of when it was placed, by
    /// paying a higher post-only priority rate than those orders
    /// ([`Simulator::with_alo_priority`]).
    pub fn jumped(&self) -> Sz {
        Sz(self.jumped)
    }

    /// Historical size that went ahead of this order while it rested, by
    /// post-only priority (`insertBefore`, a higher rate, or the
    /// pessimistic bound). Saturates at `u64::MAX` across cancellations.
    pub fn passed(&self) -> Sz {
        Sz(self.passed)
    }

    /// Move the last historical orders ahead of this one, `moved` (front
    /// first: oid, size, block time of the add), behind it: it outbid them
    /// in the priority window.
    pub(crate) fn jump(&mut self, moved: &[(u64, u64, u64)]) {
        for &(o, s, _) in moved {
            if self.ahead_oids.remove(&o) {
                self.ahead = self.ahead.saturating_sub(s);
                self.jumped += s;
            }
        }
        self.outbid = moved.iter().map(|&(o, _, ts)| (o, ts)).collect();
        self.behind
            .splice(0..0, moved.iter().map(|&(o, s, _)| (o, s)));
    }

    /// Give this order's own rate and the rates the next adds paid, by oid
    /// (an oid missing from them paid nothing), or `None` when what they
    /// paid is not known. For [`crate::live`], whose rates come block by
    /// block: only the rate of the add being read is ever looked up.
    pub(crate) fn set_rates(&mut self, prio: Option<(u64, Arc<FxHashMap<u64, u64>>)>) {
        self.prio = prio;
    }

    /// Whether a later add could still go ahead of this order by priority
    /// at `ts_ns`.
    pub(crate) fn window_open(&self, ts_ns: u64) -> bool {
        self.tail_until_ms.is_some_and(|t| ts_ns / 1_000_000 < t)
    }

    /// Whether an order this one outbid has been on the book for the whole
    /// priority window at `ts_ns` and is still behind it. A new order only
    /// sorts into the tail of orders younger than the window, and that tail
    /// then starts behind the outbid order: "`B` has already locked in its
    /// place in queue because `A` has been on the book for `T`, and `B` sits
    /// before `A`" (Hyperliquid's priority fees doc, "ALO priority").
    fn locked_in(&self, ts_ns: u64) -> bool {
        self.outbid
            .iter()
            .any(|&(_, ts)| !alo_window_open(ts, ts_ns))
            || self
                .outbid_own
                .iter()
                .any(|(gone, until)| *until <= ts_ns / 1_000_000 && !gone.load(Ordering::Relaxed))
    }

    /// Note that this order went ahead of `older`, a hypothetical order at
    /// its price ([`Self::outbids`]). `older` stands behind it from now on,
    /// so once `older` has been on the book for the whole window, and while
    /// it rests, it ends the tail behind this order as a historical order
    /// would.
    pub(crate) fn went_ahead_of(&mut self, older: &mut Self) {
        if let Some(until) = older.tail_until_ms {
            let gone = older.gone.get_or_insert_with(Arc::default);
            self.outbid_own.push((Arc::clone(gone), until));
        }
    }

    /// Keep this order, just placed, behind `front`, a hypothetical order
    /// at its price that it did not go ahead of. What stands ahead of
    /// `front` stands ahead of this order too, so the historical orders it
    /// jumped ([`Self::jump`]) up to the last one `front` has ahead go back
    /// in front of it: the tail it sorted into starts behind `front`.
    pub(crate) fn stay_behind(&mut self, front: &Self) {
        let Some(last) = self
            .behind
            .iter()
            .rposition(|(o, _)| front.ahead_oids.contains(o))
        else {
            return;
        };
        let back: Vec<_> = self.behind.drain(..=last).collect();
        for (o, s) in back {
            self.outbid.retain(|&(b, _)| b != o);
            self.jumped = self.jumped.saturating_sub(s);
            self.go_ahead(o, s);
        }
    }

    /// Close the block. Size still owed (see [`Self::on_event`]) has no
    /// explanation in the data: it is dropped and counted as an anomaly.
    pub fn end_block(&mut self) {
        if self.owed > 0 {
            self.anomalies += 1;
            self.owed = 0;
        }
    }

    /// Account for one historical event, seen before it is applied to
    /// `book`. Returns the size this order fills because of it.
    ///
    /// A trade on an order behind this one while size is still ahead is
    /// held as owed. Hyperliquid's matching skips resting orders that fail
    /// a check at match time (margin, self-trade, reduce-only) and cancels
    /// them, and the data lists those cancels after the fills, in the same
    /// block. When they clear the queue ahead, the owed size fills this
    /// order. What is still owed when the block ends is an anomaly
    /// ([`Self::end_block`]).
    ///
    /// An order on the other side that could take liquidity (any order that
    /// is not post-only) and comes to rest at a price that crosses this
    /// order would have traded with it before resting, so the size it rests
    /// with fills this order. History never shows that for a real resting
    /// order, only for a hypothetical one.
    pub fn on_event(&mut self, book: &Book, e: &Event) -> u64 {
        let (traded, left) = event_sizes(book, e);
        self.on_flow(e, traded, left, None)
    }

    /// [`Self::on_event`] with the sizes given: `traded` is the size the
    /// event trades against its historical order, `left` the size that
    /// order leaves its level with. With a `pool`, every fill and every
    /// owed size is taken from it and capped by it, so that orders reading
    /// the same flow in turn never share one lot ([`Flow::Shared`]).
    pub(crate) fn on_flow(
        &mut self,
        e: &Event,
        traded: u64,
        left: u64,
        mut pool: Option<&mut u64>,
    ) -> u64 {
        // The twin keeps its place after the original leaves. An insert
        // before a later reuse of the ID no longer refers to this place.
        if self.own == Some(e.oid) && matches!(e.kind, EventKind::Remove { .. }) {
            self.own = None;
        }
        if self.remaining == 0 || self.hidden == Some(e.oid) {
            return 0;
        }
        if e.side != self.side {
            let crosses = match self.side {
                Side::Bid => e.px <= self.px,
                Side::Ask => e.px >= self.px,
            };
            return match e.kind {
                EventKind::Add { sz, .. } if crosses && e.class == Class::Taker => {
                    self.take_from(sz.0, &mut pool)
                }
                _ => 0,
            };
        }
        if let EventKind::Add { sz, insert_before } = e.kind {
            if e.px == self.px {
                self.on_add(e, sz.0, insert_before);
            }
            return 0;
        }
        if e.px == self.px {
            if !self.behind.is_empty() {
                if matches!(e.kind, EventKind::Remove { .. }) {
                    self.behind.retain(|&(o, _)| o != e.oid);
                    self.outbid.retain(|&(o, _)| o != e.oid);
                } else {
                    self.cut_behind(e.oid, left);
                }
            }
            if self.ahead_oids.contains(&e.oid) {
                self.ahead = self.ahead.saturating_sub(left);
                if matches!(e.kind, EventKind::Remove { .. }) {
                    self.ahead_oids.remove(&e.oid);
                }
                if self.ahead == 0 && self.owed > 0 {
                    let owed = std::mem::take(&mut self.owed);
                    return self.take(owed);
                }
                return 0;
            }
            if traded == 0 {
                return 0;
            }
            if self.ahead > 0 {
                let deferred = match pool {
                    None => traded,
                    Some(ref mut p) => {
                        let r = traded
                            .min(**p)
                            .min(self.remaining.saturating_sub(self.owed));
                        **p -= r;
                        r
                    }
                };
                // One block can turn over more than a level can hold at once.
                // Settlement can never consume more than the remaining u64 lots.
                self.owed = self.owed.saturating_add(deferred);
                return 0;
            }
            return self.take_from(traded, &mut pool);
        }
        let through = match self.side {
            Side::Bid => e.px < self.px,
            Side::Ask => e.px > self.px,
        };
        if through && traded > 0 {
            self.take_from(traded, &mut pool)
        } else {
            0
        }
    }

    /// A priced add can jump another historical order without passing us.
    /// Keep the recorded order for a later add whose rate is missing.
    fn insert_behind(&mut self, oid: u64, sz: u64, anchor: Option<u64>) {
        if let Some(i) = anchor.and_then(|a| self.behind.iter().position(|&(o, _)| o == a)) {
            self.behind.insert(i, (oid, sz));
        } else {
            self.behind.push((oid, sz));
        }
    }

    /// A same-level add (see [`Self::on_flow`]).
    fn on_add(&mut self, e: &Event, sz: u64, insert_before: Option<u64>) {
        // A post-only order placed by priority directly in front of an
        // order ahead of this one is ahead of this one too
        // (`insertBefore`, node data only).
        //
        // While this order, which paid no fee, is in its window, every
        // order behind it is younger, so in the window too, and the
        // level's tail from this order back is sorted by fee rate. A
        // priority add outranks this order, and so does every order
        // behind it that the add did not jump: it went in front of the
        // first order with a lower rate, so those it skipped paid at
        // least as much (Hyperliquid's priority fees doc, "ALO
        // priority"). A payer that found nothing to jump shows no
        // `insertBefore` until a later add skips it, so this is a
        // lower bound on what goes ahead; [`Self::assume_window_adds_paid`]
        // is the upper one.
        // With the add's rate known, an add in front of the hidden order is
        // placed by its rate like any other: where the hidden order stood
        // is not part of the question.
        let priced = self
            .prio
            .as_ref()
            .is_some_and(|(_, r)| r.contains_key(&e.oid));
        let ahead_of_us = |a: u64| {
            self.ahead_oids.contains(&a)
                || self.own == Some(a)
                || (self.hidden == Some(a) && !priced)
        };
        if insert_before.is_some_and(ahead_of_us) {
            self.go_ahead(e.oid, sz);
            self.passed = self.passed.saturating_add(sz);
        } else if let Some((own, rate)) = self
            .prio
            .as_ref()
            .map(|(own, r)| (*own, r.get(&e.oid).copied()))
            // An add the data shows jumping (`insertBefore`) whose rate was
            // not read (blocks the rates don't cover, or an action the
            // reader skips) paid something unknown: placed as without
            // rates below, the lower bound, not as unpaid.
            .filter(|(_, rate)| rate.is_some() || insert_before.is_none())
            .map(|(own, rate)| (own, rate.unwrap_or(0)))
        {
            // Rates known: inside this order's window the tail is
            // sorted by rate, highest first, and an equal rate stays
            // behind the older order. An outbid order whose window is
            // over ends the tail behind this order.
            if self.tracks_behind(e.ts_ns) {
                if rate > own && !self.locked_in(e.ts_ns) {
                    self.go_ahead(e.oid, sz);
                    self.passed = self.passed.saturating_add(sz);
                } else {
                    self.insert_behind(e.oid, sz, insert_before);
                }
            }
        } else if self.tracks_behind(e.ts_ns) {
            // Even an unknown payer cannot sort past an expired order
            // behind us. Its anchor may be farther back in the young tail.
            if (insert_before.is_some() || self.all_paid) && !self.locked_in(e.ts_ns) {
                let skipped = insert_before
                    .and_then(|a| self.behind.iter().position(|&(o, _)| o == a))
                    .unwrap_or(if self.all_paid { self.behind.len() } else { 0 });
                let moved: Vec<_> = self.behind.drain(..skipped).collect();
                for (o, s) in moved {
                    // One we had outbid no longer stands behind us, so the
                    // end of its window does not lock our place.
                    self.outbid.retain(|&(b, _)| b != o);
                    self.go_ahead(o, s);
                    self.passed = self.passed.saturating_add(s);
                }
                self.go_ahead(e.oid, sz);
                self.passed = self.passed.saturating_add(sz);
            } else {
                self.insert_behind(e.oid, sz, insert_before);
            }
        }
    }

    /// Whether this order, resting since `ts_ns` and paying `own`, went
    /// ahead of `older`, another hypothetical order that rests at its price
    /// and pays `rate`. The rule is the one for historical orders
    /// ([`outbid_tail`]): `older` is in its priority window, paid less, is
    /// not locked in, and no historical order that kept its place stands
    /// between the two.
    pub(crate) fn outbids(&self, own: u64, older: &Self, rate: u64, ts_ns: u64) -> bool {
        own > rate
            && older.window_open(ts_ns)
            && !older.locked_in(ts_ns)
            && self
                .ahead_oids
                .iter()
                .all(|o| older.ahead_oids.contains(o) || older.hidden == Some(*o))
    }

    /// Free the lists only a resting order's queue needs. The counters stay.
    pub(crate) fn retire(&mut self) {
        self.prio = None;
        self.ahead_oids = FxHashSet::default();
        self.behind = Vec::new();
        self.outbid = Vec::new();
        self.outbid_own = Vec::new();
        if let Some(gone) = self.gone.take() {
            gone.store(true, Ordering::Relaxed);
        }
    }

    /// Count the historical order `oid` of size `sz` ahead of this one.
    fn go_ahead(&mut self, oid: u64, sz: u64) {
        // Observers see the add before Book::apply can reject an
        // overflowing level. Valid ahead size always fits in the level.
        self.ahead = self.ahead.saturating_add(sz);
        self.ahead_oids.insert(oid);
    }

    /// Size `oid` lost to a hypothetical taker: ahead of this order, or
    /// behind it, where it may yet go ahead with what it has left.
    fn deplete(&mut self, oid: u64, sz: u64) {
        if self.ahead_oids.contains(&oid) {
            self.ahead = self.ahead.saturating_sub(sz);
        } else {
            self.cut_behind(oid, sz);
        }
    }

    /// In impact mode an outbid order can run out of size before the
    /// recording removes it. It no longer locks our place in the tail.
    fn cut_behind(&mut self, oid: u64, sz: u64) {
        if let Some((_, left)) = self.behind.iter_mut().find(|(o, _)| *o == oid) {
            *left = left.saturating_sub(sz);
            if *left == 0 {
                self.outbid.retain(|&(o, _)| o != oid);
            }
        }
    }

    fn take_from(&mut self, traded: u64, pool: &mut Option<&mut u64>) -> u64 {
        match pool {
            None => self.take(traded),
            Some(p) => {
                let owed = self.owed;
                let f = self.take(traded.min(**p));
                // Size owed since earlier trades holds lots for this order.
                // Those it has no room for any more go to the next one. The
                // fill itself stays: the size owed may never be released.
                self.owed = owed.min(self.remaining);
                **p = **p - f + (owed - self.owed);
                f
            }
        }
    }

    /// Fill this order by up to `lots` from flow it does not read itself
    /// (the study's unfilled IOCs); returns what it took.
    pub(crate) fn consume(&mut self, lots: u64) -> u64 {
        let filled = self.take(lots);
        // When a merged study keeps this queue for another batch, an
        // IOC can use up room previously reserved for a delayed print.
        // A later sweep can only release what is still reserved.
        self.owed = self.owed.min(self.remaining);
        filled
    }

    fn take(&mut self, traded: u64) -> u64 {
        let f = traded.min(self.remaining);
        self.remaining -= f;
        if self.remaining == 0 {
            self.owed = 0; // nothing left to claim
        }
        f
    }
}

/// (size traded against the event's historical order, size the order
/// leaves its level with), from the book before the event.
pub(crate) fn event_sizes(book: &Book, e: &Event) -> (u64, u64) {
    match e.kind {
        EventKind::Add { .. } => (0, 0),
        EventKind::Fill { before, after } => {
            let d = before.0.saturating_sub(after.0);
            (d, d)
        }
        EventKind::Resize { before, after } => (0, before.0.saturating_sub(after.0)),
        EventKind::Remove { reason } => {
            let s = book.size_of(e.oid).map_or(0, |s| s.0);
            (if reason == RemoveReason::Fill { s } else { 0 }, s)
        }
    }
}

/// The lots an event offers to hypothetical orders that share the flow
/// ([`Flow::Shared`]), when it trades `traded`: what it trades, or the size
/// an arriving order rests with.
pub(crate) fn lots_offered(e: &Event, traded: u64) -> u64 {
    match e.kind {
        EventKind::Add { sz, .. } => sz.0,
        _ => traded,
    }
}

/// Sort key of price then time priority among hypothetical orders:
/// `arrival` is the order's place in time at its price.
pub(crate) fn priority_key(side: Side, px: Px, arrival: u64) -> (bool, i64, u64) {
    match side {
        // Complement reverses signed order even at i64::MIN.
        Side::Bid => (false, !px.0, arrival),
        Side::Ask => (true, px.0, arrival),
    }
}

/// Time in force of a hypothetical order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tif {
    /// Post-only: rejected if it would cross, otherwise rests. Sorted first.
    Alo,
    /// Takes what crosses, rests the remainder. Sorted with the takers.
    Gtc,
    /// Takes what crosses, the remainder expires. Sorted with the takers.
    Ioc,
}

/// When a hypothetical cancel runs inside its block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CancelTiming {
    /// Hyperliquid's rule (DESIGN.md S2): cancels run before the batch's
    /// GTC and IOC orders.
    #[default]
    BeforeTakers,
    /// Counterfactual: the cancel runs after every taker of its block.
    AfterTakers,
}

/// How several resting hypothetical orders read the same historical flow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Flow {
    /// They share it, as orders of one trader would: each lot fills at most
    /// one of them, in price then time priority (a post-only order that
    /// paid to go ahead of a younger, cheaper one of yours is ahead of it).
    #[default]
    Shared,
    /// Each reads all of it, as if it were the only hypothetical order.
    /// Several open at once on one side can then fill on the same lots, so
    /// their fills must not be added up. For many unrelated what-ifs in one
    /// run, such as the held-out fill tests. This was the default up to
    /// 0.13.0.
    PerOrder,
}

/// Simulator settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimConfig {
    /// Blocks between submitting an action and its taking effect. At least
    /// 1: an action cannot land in the block it was submitted after.
    /// Not used after [`Simulator::with_delays`].
    pub latency: NonZeroU64,
    /// Where cancels run inside their block.
    pub cancel_timing: CancelTiming,
    /// Whether resting hypothetical orders share the historical flow. They
    /// do by default, and always with [`Self::impact`].
    pub flow: Flow,
    /// Market-impact mode (opt-in, DESIGN.md section 7): hypothetical
    /// takers take size from the historical orders they hit, for every
    /// later event. Off by default, where the historical book is never
    /// changed and two hypothetical takers can take the same resting size.
    pub impact: bool,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            latency: NonZeroU64::MIN,
            cancel_timing: CancelTiming::default(),
            flow: Flow::default(),
            impact: false,
        }
    }
}

/// Handle of a hypothetical order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OrderId(pub u32);

/// Lifecycle of a hypothetical order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Submitted, not yet reached its block.
    Pending,
    /// Resting on the book.
    Resting,
    /// Fully filled.
    Filled,
    /// Canceled while resting.
    Canceled,
    /// IOC remainder expired.
    Expired,
    /// ALO that would have crossed, or, with
    /// [`Simulator::with_order_rules`], an order (or a modify's replacement)
    /// whose price or size Hyperliquid rejects.
    Rejected,
    /// Replacement order of a modify that found the original no longer
    /// resting (filled, canceled, expired or never placed). Hyperliquid
    /// rejects such a modify, so the replacement never reaches the book.
    NotModified,
}

/// A hypothetical order and its state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimOrder {
    /// Side.
    pub side: Side,
    /// Limit price.
    pub px: Px,
    /// Original size.
    pub sz: Sz,
    /// Time in force.
    pub tif: Tif,
    /// Block in which the order reaches the book ([`Block::index`]). With
    /// [`Simulator::with_delays`] it is `u64::MAX` until the order gets
    /// there, since whoever sent it could not know, and stays so for an
    /// order refused on submission.
    pub live_block: u64,
    /// Status.
    pub status: Status,
    /// Filled size so far.
    pub filled: Sz,
    /// A cancel arrived when the order was not resting, so it did nothing.
    pub cancel_missed: bool,
    /// For the replacement order of a modify, the order it replaces.
    pub replaces: Option<OrderId>,
}

/// Maker or taker side of a fill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Liquidity {
    /// The hypothetical order was resting.
    Maker,
    /// The hypothetical order crossed on arrival.
    Taker,
}

/// One fill of a hypothetical order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimFill {
    /// Order.
    pub id: OrderId,
    /// Block index ([`Block::index`]).
    pub block: u64,
    /// Block time.
    pub ts_ns: u64,
    /// Price.
    pub px: Px,
    /// Size.
    pub sz: Sz,
    /// Maker or taker.
    pub liquidity: Liquidity,
}

/// Position of a resting hypothetical order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuePosition {
    /// Historical size ahead of the order at its price.
    pub ahead: Sz,
    /// Unfilled size of the order.
    pub remaining: Sz,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Place(OrderId),
    Cancel(OrderId),
    /// Cancel `old` and place `new` as one action, sorted by `new`'s time in
    /// force (DESIGN.md S2).
    Modify {
        old: OrderId,
        new: OrderId,
    },
}

type RankedByTime = FxHashMap<u64, Vec<RankedTaker>>;

#[derive(Clone, Debug, Default)]
struct State {
    cfg: SimConfig,
    orders: Vec<SimOrder>,
    queues: Vec<Option<Queue>>,
    resting: Vec<OrderId>,
    /// Place of every resting order in `resting`, by id. Stale for others.
    slots: Vec<usize>,
    /// The resting orders by side and price, to find those an event reaches.
    by_price: PriceIndex<OrderId>,
    /// Reused buffer: places in `resting` of the orders an event reaches.
    reached: Vec<usize>,
    /// Orders whose queue became owed size in this block.
    owing: Vec<OrderId>,
    /// Reused ordering buffer, independent of swap removals during matching.
    share_order: Vec<OrderId>,
    pending: Vec<(u64, Action)>,
    /// Pending actions whose delay was drawn with no block time to go by:
    /// nothing replayed yet, in a window without events. Their places in
    /// `pending` and their kinds, for [`Simulator::resume`] to draw again.
    blind: Vec<(usize, delays::Action)>,
    fills: Vec<SimFill>,
    block: u64,
    /// Impact mode: size of each historical order taken by hypothetical
    /// takers and still shown by history.
    taken: FxHashMap<u64, u64>,
    /// When each order came to rest, for time priority. An order that paid
    /// to go ahead of others of ours takes the earliest of their places
    /// ([`State::take_place`]).
    rested_at: Vec<u64>,
    /// For each order, the historical order it stands in for, if any
    /// ([`Simulator::submit_replacing`]).
    hidden: Vec<Option<u64>>,
    /// [`Simulator::assume_window_adds_paid`].
    all_paid: bool,
    /// [`Simulator::assume_first_in_block`].
    first_in_block: bool,
    /// [`Simulator::with_alo_priority`]: own rate, historical rates.
    prio: Option<(u64, Arc<FxHashMap<u64, u64>>)>,
    /// The rate each order was submitted with after
    /// [`Simulator::set_alo_rate`]; `None` pays the rate in `prio`.
    own_rates: Vec<Option<u64>>,
    /// The rate the next submissions pay ([`Simulator::set_alo_rate`]).
    next_rate: Option<u64>,
    /// Cumulative raw placement fees. Overflow is permanent for this replay.
    placement_fees: Option<u128>,
    /// With `prio`: historical adds of the last
    /// [`ALO_PRIORITY_WINDOW_NS`], (block time, oid), oldest first.
    young: VecDeque<(u64, u64)>,
    /// Build the recent-order map lazily, once per placement phase.
    recent_adds: std::sync::OnceLock<FxHashMap<u64, u64>>,
    next_rest: u64,
    /// When set, orders that break Hyperliquid's order rules are rejected
    /// on submission ([`Simulator::with_order_rules`]).
    rules: Option<Scale>,
    /// Times or, when `paid_by_height` is set, heights with a historical priority
    /// fee ([`Simulator::with_paid_takers`]). `None`: unknown.
    /// Forks share both histories until a later window adds entries.
    paid: Option<Arc<FxHashSet<u64>>>,
    paid_by_height: bool,
    current_height: Option<u64>,
    /// [`Simulator::with_taker_priority`]: the takers that paid, by block
    /// time. `None`: not given.
    ranked: Option<Arc<RankedByTime>>,
    /// The rate the next IOC orders pay.
    taker_rate: u64,
    /// The rate each order pays as a taker, 0 for all but IOC orders.
    taker_rates: Vec<u64>,
    /// Cumulative raw taker priority fees, as `placement_fees`.
    taker_fees: Option<u128>,
    /// [`Simulator::with_delays`]: the delays and the seed.
    delays: Option<(Arc<Delays>, u64)>,
    /// The last block times, for [`ioc_lead_blocks`].
    times: VecDeque<u64>,
    /// The block's paying IOC orders waiting for the takers that outrank
    /// them: each with the event it runs right after, first to run first.
    outranked: VecDeque<(u64, OrderId)>,
    /// The last batch of the block, while `outranked` is not empty.
    batch: Option<Batch>,
    /// First and last stream positions of the block being ranked.
    rank_bounds: (u64, u64),
}

impl State {
    // A higher-paying queue observes retirement of the orders it jumped.
    // Preserve those links inside a fork without sharing mutable flags
    // with the source, including links to orders that already retired.
    fn fork(&self) -> Self {
        let mut copy = self.clone();
        let mut flags = FxHashMap::default();
        let mut detach = |flag: &mut Arc<AtomicBool>| {
            let local = flags
                .entry(Arc::as_ptr(flag))
                .or_insert_with(|| Arc::new(AtomicBool::new(flag.load(Ordering::Relaxed))));
            *flag = Arc::clone(local);
        };
        for q in copy.queues.iter_mut().flatten() {
            if let Some(flag) = &mut q.gone {
                detach(flag);
            }
            for (flag, _) in &mut q.outbid_own {
                detach(flag);
            }
        }
        copy
    }

    /// The clock alone may name several heights. Only the ranks from
    /// events of this block can affect its taker order.
    fn ranked_here(&self, t: &RankedTaker) -> bool {
        let (first, last) = self.rank_bounds;
        (first..=last).contains(&t.last_seq)
    }

    /// Whether this batch's hypothetical GTC and IOC orders run after its
    /// historical takers: from the fees' launch, in a block where a taker
    /// paid one, or in every block when the data does not say.
    fn takers_go_last(&self, b: &Batch) -> bool {
        // Ranked arrivals also establish payment, even when a resumed
        // window only supplied detailed ranks and no block summary.
        let key = if self.paid_by_height {
            self.current_height
        } else {
            Some(b.ts_ns)
        };
        b.ts_ns >= PRIORITY_FEES_LIVE_NS
            && (self
                .paid
                .as_ref()
                .is_none_or(|p| key.is_none_or(|k| p.contains(&k)))
                || self
                    .ranked
                    .as_ref()
                    .and_then(|r| r.get(&b.ts_ns))
                    .is_some_and(|ts| ts.iter().any(|t| self.ranked_here(t))))
    }

    /// Take the paying IOC orders due in this batch, at the start of its
    /// takers: run those nobody in the block outranks, and queue the
    /// others behind the takers that do.
    fn rank_takers(&mut self, book: &Book, b: &Batch) {
        let due = self.take_due(
            b,
            |s, a| matches!(a, Action::Place(id) if s.taker_rates[id.0 as usize] > 0),
        );
        if due.is_empty() {
            return;
        }
        let takers = self.ranked.as_ref().and_then(|r| r.get(&b.ts_ns));
        let in_block = || takers.into_iter().flatten().filter(|t| self.ranked_here(t));
        // Paid, but by whom is not known: behind all of them.
        let unknown = in_block().next().is_none()
            && if self.ranked.is_some() && self.paid.is_none() {
                false
            } else {
                self.takers_go_last(b)
            };
        // A run of IOC orders at one rate shares a single scan of the
        // historical takers. Keep the cache local to this batch.
        let mut last_rank = None;
        let mut ranked: Vec<(Option<u64>, u64, OrderId)> = due
            .into_iter()
            .filter_map(|a| match a {
                Action::Place(id) => Some(id),
                _ => None,
            })
            .map(|id| {
                let rate = self.taker_rates[id.0 as usize];
                let after = if unknown {
                    Some(u64::MAX)
                } else if let Some((_, after)) = last_rank.filter(|(previous, _)| *previous == rate)
                {
                    after
                } else {
                    let after = outranked_until(in_block().map(|t| (t.last_seq, t.rate)), rate);
                    last_rank = Some((rate, after));
                    after
                };
                (after, rate, id)
            })
            .collect();
        // Among themselves, the highest rate first, then as submitted.
        ranked.sort_by_key(|&(after, rate, _)| (after, std::cmp::Reverse(rate)));
        for (after, _, id) in ranked {
            match after {
                None => self.place_taker(book, b, id),
                Some(seq) => self.outranked.push_back((seq, id)),
            }
        }
        self.batch = Some(*b);
    }

    /// Run the queued IOC orders whose turn comes before event `seq`.
    fn run_outranked(&mut self, book: &Book, seq: u64) {
        let Some(b) = self.batch else {
            return;
        };
        while let Some(&(after, id)) = self.outranked.front() {
            if after >= seq {
                return;
            }
            self.outranked.pop_front();
            self.place_taker(book, &b, id);
        }
    }
}

/// A [`Simulator`] between two windows of events ([`Simulator::suspend`]):
/// the book and every hypothetical order, queue position, pending action
/// and fill. It borrows no events.
#[derive(Debug)]
pub struct SimCarry {
    replay: crate::replay::ReplayCarry,
    st: State,
}

impl Clone for SimCarry {
    fn clone(&self) -> Self {
        Self {
            replay: self.replay.clone(),
            st: self.st.fork(),
        }
    }
}

impl SimCarry {
    /// The replay part: the book and the last block.
    #[must_use]
    pub fn replay(&self) -> &crate::replay::ReplayCarry {
        &self.replay
    }

    /// Add block times where a historical taker paid a priority fee, for
    /// the next window ([`Simulator::with_paid_takers`]). Adding to a
    /// simulator that was never told which takers paid starts the set.
    pub fn add_paid_takers(&mut self, block_times: impl IntoIterator<Item = u64>) {
        if self.st.paid_by_height {
            self.st.paid = None;
            self.st.paid_by_height = false;
        }
        let paid = self.st.paid.get_or_insert_with(Arc::default);
        let mut times = block_times.into_iter().peekable();
        if times.peek().is_some() {
            Arc::make_mut(paid).extend(times);
        }
    }

    /// Replace the paid heights for a new node window. Its sequence
    /// numbers may restart at zero, so also discard the previous ranks.
    /// Supply any new ranks with [`Self::add_ranked_takers`] afterwards.
    pub fn replace_paid_taker_heights(&mut self, heights: impl IntoIterator<Item = u64>) {
        self.st.paid_by_height = true;
        self.st.paid = Some(Arc::new(heights.into_iter().collect()));
        self.st.ranked = None;
    }

    /// Add the takers of the next window that paid, for a simulator given
    /// [`Simulator::with_taker_priority`].
    pub fn add_ranked_takers(&mut self, takers: impl IntoIterator<Item = RankedTaker>) {
        self.st.add_ranked(takers);
    }
}

impl State {
    fn add_ranked(&mut self, takers: impl IntoIterator<Item = RankedTaker>) {
        let ranked = self.ranked.get_or_insert_with(Arc::default);
        let mut takers = takers.into_iter().peekable();
        if takers.peek().is_none() {
            return;
        }
        let map = Arc::make_mut(ranked);
        for t in takers {
            map.entry(t.ts_ns).or_default().push(t);
        }
    }
}

/// A replay with hypothetical orders.
#[derive(Debug)]
pub struct Simulator<'a> {
    replay: Replay<'a>,
    st: State,
}

impl Clone for Simulator<'_> {
    fn clone(&self) -> Self {
        Self {
            replay: self.replay.clone(),
            st: self.st.fork(),
        }
    }
}

impl<'a> Simulator<'a> {
    /// Simulate on a window that passed reconciliation
    /// ([`crate::reconcile::verified_replay`]). Use this for real data.
    #[must_use]
    pub fn verified(window: crate::reconcile::Reconciled<'a>, cfg: SimConfig) -> Self {
        Self::unverified(window.into_replay(), cfg)
    }

    /// Simulate on a replay nobody checked: hand-built events in tests,
    /// or data from a source hyperghost cannot reconcile. Fills on such a
    /// replay are only as good as its events. Wraps a replay that has not
    /// started yet, or that is between blocks. Use the applied blocks of
    /// this window to estimate IOC lead time. Across windows use
    /// [`Self::resume`] to keep the full interval history.
    #[must_use]
    pub fn unverified(replay: Replay<'a>, cfg: SimConfig) -> Self {
        // Match note_block_time without replaying the book or reading any
        // future events. Equal times at different heights are distinct blocks.
        let mut times = VecDeque::with_capacity(INTERVALS + 1);
        let mut later = None;
        for e in replay.events()[..replay.position()].iter().rev() {
            let key = (e.ts_ns, e.block);
            if later != Some(key) {
                times.push_front(e.ts_ns);
                if times.len() == INTERVALS + 1 {
                    break;
                }
                later = Some(key);
            }
        }
        // Immediately after Replay::resume the clock is known even if the
        // new window is empty. Measured delays use that clock.
        if times.is_empty() {
            times.extend(replay.last_time_ns());
        }
        Self {
            replay,
            st: State {
                cfg,
                placement_fees: Some(0),
                taker_fees: Some(0),
                times,
                ..State::default()
            },
        }
    }

    /// Hand a finished simulation on to the next window's events
    /// ([`crate::replay::Replay::suspend`]). `None` while events are left
    /// or after an error.
    #[must_use]
    pub fn suspend(self) -> Option<SimCarry> {
        Some(SimCarry {
            replay: self.replay.suspend()?,
            st: self.st,
        })
    }

    /// Continue a suspended simulation over the events that follow it:
    /// the same fills, in the same blocks, as one simulation over both
    /// windows' events. The windows must meet between two blocks
    /// ([`Replay::resume`]): a cut inside a block is reported as a gap.
    #[must_use]
    pub fn resume(carry: SimCarry, events: &'a [Event]) -> Self {
        let mut sim = Self {
            replay: Replay::resume(carry.replay, events),
            st: carry.st,
        };
        sim.draw_blind();
        sim
    }

    /// Draw again the delays of actions sent when no block time was known
    /// ([`Self::due`]), now that this window says when the first block is.
    fn draw_blind(&mut self) {
        let (Some((d, seed)), Some(first)) = (self.st.delays.clone(), self.replay.events().first())
        else {
            return;
        };
        let done = self.replay.blocks_done();
        for (i, action) in std::mem::take(&mut self.st.blind) {
            let k = d.draw(seed, first.ts_ns, action);
            self.st.pending[i].0 = done.saturating_add(k.get() - 1);
        }
    }

    /// Reject orders that Hyperliquid would reject for their price or size
    /// ([`Scale::check_order`]: at most 5 significant figures for a
    /// fractional price, a positive size, an order value of at least $10).
    /// Such an order ends as [`Status::Rejected`] without reaching the book;
    /// a modify to such a price or size leaves the original order as it is.
    ///
    /// Without it the simulator accepts any price and size on the scale's
    /// grid, which suits one-lot probes but lets an order rest at a price
    /// no real order could use. The Python bindings always set it.
    #[must_use]
    pub fn with_order_rules(mut self, scale: Scale) -> Self {
        self.st.rules = Some(scale);
        self
    }

    /// Say which blocks had a historical taker that paid a priority fee,
    /// by block time (`NodeData::paid_taker_blocks` from node fills'
    /// `priorityGas`). From the fees' launch a hypothetical GTC or IOC
    /// order, which pays none, runs after the historical takers of such a
    /// block and ahead of them elsewhere (they paid nothing either, and
    /// arrival order is not in the data). Without this call it runs after
    /// them in every block from the launch: the conservative bound.
    #[must_use]
    pub fn with_paid_takers(mut self, block_times: impl IntoIterator<Item = u64>) -> Self {
        self.st.paid_by_height = false;
        self.st.paid = Some(Arc::new(block_times.into_iter().collect()));
        self
    }

    /// As [`Self::with_paid_takers`], keyed by node height to separate
    /// blocks with identical timestamps. Without heights assume payment.
    #[must_use]
    pub fn with_paid_taker_heights(mut self, heights: impl IntoIterator<Item = u64>) -> Self {
        self.st.paid_by_height = true;
        self.st.paid = Some(Arc::new(heights.into_iter().collect()));
        self
    }

    /// Make every hypothetical IOC order pay `rate` for priority, in units
    /// of 10^-8 of filled notional (10,000 is 1 bp; 0 pays nothing, as
    /// without this call). `takers` are the historical takers that paid,
    /// with the rate of each ([`crate::node::ranked_takers`]).
    ///
    /// Two things follow, from Hyperliquid's
    /// [priority fees](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/priority-fees):
    ///
    /// - **Time.** The order reaches the chain about 45 ms sooner per 1 bp,
    ///   up to 8 bps (360 ms). It takes effect that many whole blocks
    ///   before [`Self::effective_block`], at the mean interval of the last
    ///   64 blocks, but never in a block already run.
    /// - **Rank.** In its block it runs after the block's cancels, right
    ///   after the last historical taker that paid at least as much (or an
    ///   unknown rate), and so ahead of those that paid less. That assumes
    ///   it was sent at the same moment as the takers around it, since when
    ///   theirs were sent is not in the data. In a block `takers` does not
    ///   name but [`Self::with_paid_takers`] does, it runs after all.
    ///
    /// The fee is charged on what the order fills
    /// ([`Self::taker_priority_fees`]). A GTC order and a modify cannot pay,
    /// so they run as before. The sort in 70 ms buckets of orders at 8 bps
    /// or more is modeled inside one block only.
    ///
    /// # Panics
    ///
    /// Panics if `rate` is above 10^8 (100%, Hyperliquid's maximum).
    #[must_use]
    pub fn with_taker_priority(
        mut self,
        rate: u64,
        takers: impl IntoIterator<Item = RankedTaker>,
    ) -> Self {
        self.set_taker_rate(rate);
        self.st.add_ranked(takers);
        self
    }

    /// Make the IOC orders submitted from now on pay `rate`
    /// ([`Self::with_taker_priority`]). Orders already submitted keep
    /// theirs.
    ///
    /// # Panics
    ///
    /// Panics if `rate` is above 10^8.
    pub fn set_taker_rate(&mut self, rate: u64) {
        assert!(rate <= 100_000_000, "a priority rate is at most 100%");
        self.st.taker_rate = rate;
    }

    /// Priority fees owed by the hypothetical IOC orders, in the raw units
    /// of [`Self::try_alo_priority_fees`]: the sum over their fills of
    /// `|px.0| * sz.0 * rate`. Unlike the post-only fee it is charged on
    /// what fills, not on what is sent.
    ///
    /// # Errors
    ///
    /// Returns an error from the first fill that overflows the raw total
    /// onwards.
    pub fn taker_priority_fees(&self) -> Result<u128, &'static str> {
        self.st
            .taker_fees
            .ok_or("raw taker priority fees exceed u128::MAX")
    }

    /// Take the pessimistic bound of the post-only priority window: every
    /// add at a resting order's level within [`ALO_PRIORITY_WINDOW_NS`] of
    /// its placement goes ahead of it, not only those the data shows paid
    /// ([`Queue::assume_window_adds_paid`]). The default counts only adds
    /// the data proves paid, a lower bound on what jumps the order.
    #[must_use]
    pub fn assume_window_adds_paid(mut self) -> Self {
        self.st.all_paid = true;
        self
    }

    /// Take the optimistic bound of where a post-only order lands inside
    /// its block: it runs in the block's first batch, ahead of the recorded
    /// post-only adds, so it is in front of those at its price and live for
    /// the takers of every batch. The default runs it in the last batch,
    /// behind that batch's recorded post-only adds, which is the other
    /// bound. The data does not show when in a block an order that was
    /// never sent would have arrived, so the truth lies between the two.
    ///
    /// An order that would cross the book at the start of its block, and so
    /// be rejected there, runs in the last batch as by default: the bound
    /// takes the better of the two places.
    ///
    /// Only fresh post-only placements move. Modifies, cancels, and GTC and
    /// IOC orders stay in the last batch. The bound can place the order
    /// ahead of an add it would have been behind, so its fills are an upper
    /// bound from placement, not a prediction.
    #[must_use]
    pub fn assume_first_in_block(mut self) -> Self {
        self.st.first_in_block = true;
        self
    }

    /// Model post-only priority from the rates orders actually paid
    /// ([`crate::priority::read_replica`] on the node's `replica_cmds`,
    /// [`crate::priority::AloRates::rate_map`]): `rates` maps oid to rate
    /// in units of 10^-8 of resting notional, and every hypothetical
    /// post-only order pays `own_rate` in the same units (0 for none).
    ///
    /// Hyperliquid sorts the tail of each level made of orders placed in
    /// the last [`ALO_PRIORITY_WINDOW_NS`] by rate, highest first. So a
    /// hypothetical order goes ahead of the orders at the back of its level
    /// that are younger than the window and paid less than `own_rate`, and,
    /// while its own window is open, a later add at its level goes ahead of
    /// it if that add paid more. Once an order it outbid has been on the
    /// book for the whole window, its place is locked: that order ends the
    /// tail behind it. Hypothetical orders that share the flow
    /// ([`Flow::Shared`]) stand in that one queue too: an older one that a
    /// new one cannot pass ends the tail for it, so it jumps nothing that
    /// stands ahead of that order, and one it did pass locks its place
    /// like a historical order, while it rests. Equal rates keep time
    /// order. An oid not in
    /// `rates` counts as having paid nothing, so `rates` must cover the
    /// replayed blocks ([`crate::priority::AloRates::covers`]); an add the
    /// data shows jumping (`insertBefore`) whose oid is missing paid an
    /// unknown rate, and is placed as without rates (the lower bound). This
    /// replaces the bounds of [`Self::assume_window_adds_paid`], which is
    /// ignored with it; an add the data places in front of an order ahead
    /// (`insertBefore`) still goes ahead. The fee itself is charged
    /// whether or not the order fills; [`Self::alo_priority_fees`] sums it.
    #[must_use]
    pub fn with_alo_priority(self, own_rate: u64, rates: FxHashMap<u64, u64>) -> Self {
        self.with_shared_alo_priority(own_rate, Arc::new(rates))
    }

    /// [`Self::with_alo_priority`] with a map several runs share.
    pub(crate) fn with_shared_alo_priority(
        mut self,
        own_rate: u64,
        rates: Arc<FxHashMap<u64, u64>>,
    ) -> Self {
        // A replay can already be between blocks. Recover the recent
        // placements still visible in this window before tracking new ones.
        if self.st.prio.is_none() {
            let applied = &self.replay.events()[..self.replay.position()];
            if let Some(last) = applied.last() {
                for e in applied.iter().rev() {
                    if last.ts_ns.saturating_sub(e.ts_ns) >= ALO_PRIORITY_WINDOW_NS {
                        break;
                    }
                    if matches!(e.kind, EventKind::Add { .. }) {
                        self.st.young.push_front((e.ts_ns, e.oid));
                    }
                }
            }
        }
        self.st.prio = Some((own_rate, rates));
        self
    }

    /// Make every post-only order submitted from now on pay `rate` instead
    /// of the `own_rate` given to [`Self::with_alo_priority`], without which
    /// this has no effect. Orders already submitted keep theirs.
    pub fn set_alo_rate(&mut self, rate: u64) {
        self.st.next_rate = Some(rate);
    }

    /// The size a resting or finished order went ahead of when placed by
    /// its priority rate, and the size that went ahead of it by priority
    /// afterwards: `(jumped, passed)`. `None` for an order that never
    /// rested.
    pub fn priority_effect(&self, id: OrderId) -> Option<(Sz, Sz)> {
        self.st.queues[id.0 as usize]
            .as_ref()
            .map(|q| (q.jumped(), q.passed()))
    }

    /// Post-only priority fees owed by the hypothetical orders, in price
    /// times size units of the replay's scale times the rate: the sum over
    /// every fresh post-only order that rested of `|px| * sz * own_rate / 10^8`,
    /// as raw `|px.0| * sz.0 * own_rate` (divide by the scale's price and
    /// size divisors and by 10^8 for USDC). Hyperliquid charges it at
    /// placement whether or not the order fills. Zero without
    /// [`Self::with_alo_priority`].
    ///
    /// # Panics
    ///
    /// Panics if the cumulative raw fees exceed `u128::MAX`. Use
    /// [`Self::try_alo_priority_fees`] to handle that error.
    pub fn alo_priority_fees(&self) -> u128 {
        self.try_alo_priority_fees()
            .expect("ALO priority fee overflow")
    }

    /// Return [`Self::alo_priority_fees`] in constant time, with no rounding.
    /// Cancellations and replacements leave fees already charged intact.
    ///
    /// # Errors
    ///
    /// Returns an error from the first placement that overflows the raw
    /// fee total onwards. The simulated orders and fills remain available.
    pub fn try_alo_priority_fees(&self) -> Result<u128, &'static str> {
        self.st
            .placement_fees
            .ok_or("raw ALO placement fees exceed u128::MAX")
    }

    /// Apply a venue-wide withdrawal on this market between blocks.
    /// Pending arrivals are voided too, including the replacement leg
    /// of a modify. The historical book and prior fills are unchanged.
    pub fn withdraw_all(&mut self) {
        while let Some(&id) = self.st.resting.last() {
            self.st.apply_cancel(id);
        }
        // Scan the smaller collection. Repeated cancel requests can
        // outnumber the orders, especially early in a run.
        if self.st.pending.len() > self.st.orders.len() {
            for order in &mut self.st.orders {
                if order.status == Status::Pending {
                    order.status = Status::Canceled;
                }
            }
            self.st.pending.clear();
        } else {
            // Only placements and replacements create pending orders.
            for (_, action) in self.st.pending.drain(..) {
                let id = match action {
                    Action::Place(id) | Action::Modify { new: id, .. } => id,
                    Action::Cancel(_) => continue,
                };
                self.st.orders[id.0 as usize].status = Status::Canceled;
            }
        }
        // A replay error can interrupt a batch after paid takers have
        // left pending but before they have reached their turn.
        for (_, id) in self.st.outranked.drain(..) {
            self.st.orders[id.0 as usize].status = Status::Canceled;
        }
        self.st.blind.clear();
    }

    /// Give every action its delay from `delays` instead of
    /// [`SimConfig::latency`]: a constant per kind of action, or a draw from
    /// measured delays ([`crate::delays`]). `seed` numbers the run: one seed
    /// always gives the same run, and does not matter if nothing is drawn.
    ///
    /// With delays that differ, actions can overtake each other. A cancel
    /// that arrives before the order it cancels finds nothing, sets
    /// [`SimOrder::cancel_missed`] and is gone, and the order then rests
    /// until canceled again. That is what the exchange would do; a strategy
    /// that cancels orders still on their way has to check.
    ///
    /// Do not combine delays measured on IOC orders that paid for priority
    /// with [`Self::with_taker_priority`]: the time gained would count twice.
    #[must_use]
    pub fn with_delays(mut self, delays: impl Into<Arc<Delays>>, seed: u64) -> Self {
        self.st.delays = Some((delays.into(), seed));
        self
    }

    /// The delays and the seed given to [`Self::with_delays`].
    #[must_use]
    pub fn delays(&self) -> Option<(&Delays, u64)> {
        self.st.delays.as_ref().map(|(d, seed)| (&**d, *seed))
    }

    /// Queue `action`, of kind `kind`, for block `due` ([`Self::due`]).
    fn queue(&mut self, due: u64, action: Action, kind: delays::Action) {
        if self.st.delays.is_some() && self.st.times.is_empty() && self.replay.events().is_empty() {
            self.st.blind.push((self.st.pending.len(), kind));
        }
        self.st.pending.push((due, action));
    }

    /// Block in which an `action` submitted now takes effect.
    fn due(&self, action: delays::Action, lead: u64) -> u64 {
        let k = match &self.st.delays {
            None => self.st.cfg.latency,
            Some((d, seed)) => {
                // Before the first block, the time it will have. A window
                // without events does not say: [`Self::resume`] draws again.
                let now = self.st.times.back().copied();
                let now = now.or_else(|| self.replay.events().first().map(|e| e.ts_ns));
                d.draw(*seed, now.unwrap_or(0), action)
            }
        };
        // Apply priority to the delay before saturating the absolute
        // block. Otherwise an overflow silently shortens the delay.
        self.replay
            .blocks_done()
            .saturating_add((k.get() - 1).saturating_sub(lead))
    }

    /// What [`SimOrder::live_block`] shows of an order due in block `due`
    /// before it gets there.
    fn shown(&self, due: u64) -> u64 {
        if self.st.delays.is_some() {
            u64::MAX
        } else {
            due
        }
    }

    /// The underlying replay.
    pub fn replay(&self) -> &Replay<'a> {
        &self.replay
    }

    /// The historical book after the last block.
    pub fn book(&self) -> &Book {
        self.replay.book()
    }

    /// Block in which an action submitted now takes effect. An arrival
    /// beyond the representable replay range stays pending at `u64::MAX`.
    /// With [`Self::with_delays`] it is the earliest block any action could
    /// reach: the delay itself is not known when the action is sent.
    pub fn effective_block(&self) -> u64 {
        // Submitted after block t = done - 1, effective at t + k.
        let k = match &self.st.delays {
            None => self.st.cfg.latency,
            Some((d, _)) => d.min(),
        };
        self.replay.blocks_done().saturating_add(k.get() - 1)
    }

    /// Submit an order. It reaches the book in [`Self::effective_block`].
    ///
    /// # Panics
    ///
    /// Panics on the 2^32nd order of one simulator.
    pub fn submit(&mut self, side: Side, px: Px, sz: Sz, tif: Tif) -> OrderId {
        self.submit_inner(side, px, sz, tif, None)
    }

    /// Submit an order that stands in for the historical order `oid`, as
    /// [`Self::submit`] does, except that `oid` is hidden from it: never
    /// counted in its queue or as opposing liquidity at placement,
    /// and none of `oid`'s events (its fills, resizes
    /// and removal) move or fill it. Everything else sees `oid` as history
    /// shows it.
    ///
    /// Use it to ask what an order of yours that is in the data would have
    /// done with another price, size or timing, without its own trades
    /// counting twice; or, with the same price and size, to hold an order
    /// out and test the fill model on it (`docs/fidelity.md`). Only the
    /// resting part is hidden: if `oid` crossed on arrival, the fills it took
    /// stay in history as the makers' fills.
    ///
    /// # Panics
    ///
    /// Panics on the 2^32nd order of one simulator.
    pub fn submit_replacing(&mut self, oid: u64, side: Side, px: Px, sz: Sz, tif: Tif) -> OrderId {
        self.submit_inner(side, px, sz, tif, Some(oid))
    }

    fn submit_inner(
        &mut self,
        side: Side,
        px: Px,
        sz: Sz,
        tif: Tif,
        hidden: Option<u64>,
    ) -> OrderId {
        let taker_rate = if tif == Tif::Ioc {
            self.st.taker_rate
        } else {
            0
        };
        let action = if tif == Tif::Alo {
            delays::Action::PostOnly
        } else {
            delays::Action::Taker
        };
        let due = self.due(action, ioc_lead_blocks(taker_rate, &self.st.times));
        let id = OrderId(u32::try_from(self.st.orders.len()).expect("fewer than 2^32 orders"));
        self.st.orders.push(SimOrder {
            side,
            px,
            sz,
            tif,
            live_block: self.shown(due),
            status: Status::Pending,
            filled: Sz(0),
            cancel_missed: false,
            replaces: None,
        });
        self.st.queues.push(None);
        self.st.rested_at.push(0);
        self.st.slots.push(0);
        self.st.hidden.push(hidden);
        self.st.own_rates.push(self.st.next_rate);
        self.st.taker_rates.push(taker_rate);
        if self.breaks_rules(px, sz) {
            self.st.orders[id.0 as usize].status = Status::Rejected;
        } else {
            self.queue(due, Action::Place(id), action);
        }
        id
    }

    fn breaks_rules(&self, px: Px, sz: Sz) -> bool {
        self.st
            .rules
            .is_some_and(|s| s.check_order(px, sz).is_err())
    }

    /// Request a modify: cancel `id` and place a replacement of the same
    /// side at `px` for `sz`, as one action. Returns the replacement's id;
    /// [`SimOrder::replaces`] links it back.
    ///
    /// The replacement is post-only ([`Tif::Alo`]) whatever `id`'s time in
    /// force: Hyperliquid's default modify (`always_place` false, the
    /// exchange endpoint doc, "Modify an order") requires an ALO order or a
    /// GTC order that would not execute, and overrides the GTC to ALO. So a
    /// replacement that would cross is rejected ([`Status::Rejected`]), and
    /// the original is canceled all the same: the modify cancels before it
    /// places. A replacement whose price or size breaks the order rules
    /// ([`Self::with_order_rules`]) is refused before anything runs and the
    /// original stays. `always_place` true, which lets a modify take
    /// liquidity, is not modeled; submit a cancel and a new order instead.
    ///
    /// It takes effect in [`Self::effective_block`] and runs where a new
    /// post-only order runs (DESIGN.md S2 sorts a modify by the order it
    /// places), also under [`CancelTiming::AfterTakers`]. The
    /// replacement joins the back of its level, like an observed modify,
    /// which the data shows as a cancel and a new order (DESIGN.md section
    /// 7): a modify keeps no queue priority, even at the same price. If `id`
    /// is not resting when the modify runs, nothing changes and the
    /// replacement ends as [`Status::NotModified`].
    ///
    /// # Panics
    ///
    /// Panics if `id` was not returned by this simulator, or on the 2^32nd
    /// order.
    pub fn modify(&mut self, id: OrderId, px: Px, sz: Sz) -> OrderId {
        let old = self.st.orders[id.0 as usize];
        let due = self.due(delays::Action::PostOnly, 0);
        let new = OrderId(u32::try_from(self.st.orders.len()).expect("fewer than 2^32 orders"));
        self.st.orders.push(SimOrder {
            side: old.side,
            px,
            sz,
            tif: Tif::Alo,
            live_block: self.shown(due),
            status: Status::Pending,
            filled: Sz(0),
            cancel_missed: false,
            replaces: Some(id),
        });
        self.st.queues.push(None);
        self.st.rested_at.push(0);
        self.st.slots.push(0);
        let hidden = self.st.hidden[id.0 as usize];
        self.st.hidden.push(hidden);
        self.st.own_rates.push(self.st.next_rate);
        self.st.taker_rates.push(0);
        if self.breaks_rules(px, sz) {
            self.st.orders[new.0 as usize].status = Status::Rejected;
        } else {
            self.queue(
                due,
                Action::Modify { old: id, new },
                delays::Action::PostOnly,
            );
        }
        new
    }

    /// Request a cancel. It takes effect in [`Self::effective_block`], at
    /// the point set by [`SimConfig::cancel_timing`].
    pub fn cancel(&mut self, id: OrderId) {
        let due = self.due(delays::Action::Cancel, 0);
        self.queue(due, Action::Cancel(id), delays::Action::Cancel);
    }

    /// An order's state.
    pub fn order(&self, id: OrderId) -> &SimOrder {
        &self.st.orders[id.0 as usize]
    }

    /// Every order so far, indexed by [`OrderId`]: the next order gets
    /// `OrderId(orders().len())`.
    pub fn orders(&self) -> &[SimOrder] {
        &self.st.orders
    }

    /// Orders that are resting or pending (submitted, not yet in their
    /// block), resting first. Its length is the number of open orders, not
    /// of all orders so far.
    pub fn open_orders(&self) -> impl Iterator<Item = OrderId> + '_ {
        let pending = self.st.pending.iter().filter_map(|&(_, a)| match a {
            Action::Place(id) | Action::Modify { new: id, .. } => Some(id),
            Action::Cancel(_) => None,
        });
        // A replay error can stop a batch between ranking and execution.
        // After withdrawal, a delayed IOC is no longer open.
        let delayed = self
            .st
            .outranked
            .iter()
            .filter_map(|&(_, id)| (self.order(id).status == Status::Pending).then_some(id));
        self.st
            .resting
            .iter()
            .copied()
            .chain(pending)
            .chain(delayed)
    }

    /// Every fill so far, in time order.
    pub fn fills(&self) -> &[SimFill] {
        &self.st.fills
    }

    /// Queue position of a resting order; `None` for an order that is not
    /// resting (pending, filled, canceled, expired or rejected).
    pub fn queue_position(&self, id: OrderId) -> Option<QueuePosition> {
        if self.st.orders.get(id.0 as usize)?.status != Status::Resting {
            return None;
        }
        let q = self.st.queues.get(id.0 as usize)?.as_ref()?;
        Some(QueuePosition {
            ahead: q.ahead(),
            remaining: q.remaining(),
        })
    }

    /// Fills seen behind resting orders while size was still ahead (zero
    /// under strict FIFO), summed over all orders.
    pub fn anomalies(&self) -> u64 {
        self.st.queues.iter().flatten().map(Queue::anomalies).sum()
    }

    /// Run the next block with the hypothetical orders. `None` at the end of
    /// input and after the first error.
    pub fn step(&mut self) -> Option<Result<Block, ReplayError>> {
        if !self.st.pending.is_empty() {
            if self.st.paid_by_height {
                self.st.current_height = self.replay.events().get(self.replay.position())?.block;
            }
            if let Some(ranks) = &self.st.ranked {
                let events = self.replay.events();
                let start = self.replay.position();
                let first = events.get(start)?;
                if ranks.contains_key(&first.ts_ns) {
                    let block =
                        crate::replay::next_block(events, start, self.replay.blocks_done())?;
                    self.st.rank_bounds = (first.seq, events[block.end - 1].seq);
                }
            }
        }
        self.replay.step_observed(&mut self.st)
    }
}

impl State {
    /// Remove and return the pending actions due by batch `b` that match
    /// `pred`, in submission order. Each submission is taken once: two equal
    /// actions (the same order canceled twice) stay two actions.
    fn take_due(&mut self, b: &Batch, pred: impl Fn(&Self, Action) -> bool) -> Vec<Action> {
        let mut taken = Vec::new();
        // Preserve submission order in each partition, including duplicates.
        let mut keep = 0;
        for i in 0..self.pending.len() {
            let (due, a) = self.pending[i];
            if due <= b.block && pred(self, a) {
                taken.push(a);
            } else {
                if i != keep {
                    self.pending[keep] = (due, a);
                }
                keep += 1;
            }
        }
        self.pending.truncate(keep);
        taken
    }

    /// Run the due IOC and GTC places and modifies, in submission order.
    fn run_takers(&mut self, book: &Book, b: &Batch) {
        let takers = self.take_due(b, |s, a| match a {
            Action::Place(id) | Action::Modify { new: id, .. } => {
                s.orders[id.0 as usize].tif != Tif::Alo
            }
            Action::Cancel(_) => false,
        });
        if !takers.is_empty() {
            self.run_order_actions(book, b, &takers);
        }
    }

    /// Retire each replaced order from its queue and price index
    /// immediately. No maker fills run inside this phase, so move surviving
    /// slots just once, including those of replacements modified again.
    fn run_order_actions(&mut self, book: &Book, b: &Batch, actions: &[Action]) {
        let mut first = usize::MAX;
        for &action in actions {
            let id = match action {
                Action::Place(id) => id,
                Action::Modify { old, new } => {
                    let Some(slot) = self.cancel_slot(old) else {
                        self.orders[new.0 as usize].status = Status::NotModified;
                        self.orders[new.0 as usize].live_block = b.block;
                        continue;
                    };
                    if actions.len() == 1 {
                        self.remove_slot(slot);
                    } else {
                        first = first.min(slot);
                    }
                    new
                }
                Action::Cancel(_) => continue,
            };
            if self.orders[id.0 as usize].tif == Tif::Alo {
                self.place_alo(book, b, id);
            } else {
                self.place_taker(book, b, id);
            }
        }
        if first != usize::MAX {
            self.compact_resting(first);
        }
    }

    fn rest(&mut self, book: &Book, id: OrderId, sz: Sz, ts_ns: u64) {
        self.orders[id.0 as usize].status = Status::Resting;
        let o = self.orders[id.0 as usize];
        let hidden = self.hidden[id.0 as usize];
        let q = if self.cfg.impact {
            let ahead = book
                .iter_level_orders(o.side, o.px)
                .filter(|&(oid, _)| Some(oid) != hidden)
                .map(|(oid, s)| (oid, Sz(self.effective(oid, s))))
                .filter(|(_, s)| s.0 > 0);
            let mut q = Queue::from_orders(o.side, o.px, sz, ahead);
            q.hidden = hidden;
            q
        } else if let Some(h) = hidden {
            Queue::join_back_hiding(book, o.side, o.px, sz, h)
        } else {
            Queue::join_back(book, o.side, o.px, sz)
        }
        .placed_without_fee(ts_ns);
        let q = if let Some((own, rates)) = &self.prio {
            let mut q = q;
            // Only a fresh post-only submission can pay to jump.
            let own = if o.tif == Tif::Alo && o.replaces.is_none() {
                self.own_rates[id.0 as usize].unwrap_or(*own)
            } else {
                0
            };
            q.prio = Some((own, Arc::clone(rates)));
            if own > 0 {
                // Charge the original resting size once, at the rate that
                // determined this order's priority, even if it never fills.
                self.placement_fees = self.placement_fees.and_then(|total| {
                    let raw = u128::from(o.px.0.unsigned_abs())
                        .checked_mul(u128::from(o.sz.0))?
                        .checked_mul(u128::from(own))?;
                    total.checked_add(raw)
                });
                // An empty level has no historical orders to sort by rate.
                // Own orders are still ranked below, in take_place.
                if !q.ahead_oids.is_empty() {
                    let moved = self.outbid(book, &q, ts_ns, own, rates);
                    q.jump(&moved);
                }
            }
            q
        } else if self.all_paid {
            q.assume_window_adds_paid()
        } else {
            q
        };
        self.queues[id.0 as usize] = Some(q);
        self.take_place(id, ts_ns);
        self.slots[id.0 as usize] = self.resting.len();
        self.resting.push(id);
        self.by_price.insert(o.side, o.px, id);
    }

    /// Give the newly rested `id` its place in time among the hypothetical
    /// orders: last, or ahead of those at its price that it outbid
    /// ([`Queue::outbids`]), which then each move back one place. Where the
    /// orders share the flow, the first one it does not outbid also ends
    /// the tail of historical orders it sorted into
    /// ([`Queue::stay_behind`]).
    fn take_place(&mut self, id: OrderId, ts_ns: u64) {
        let new = id.0 as usize;
        self.rested_at[new] = self.next_rest;
        self.next_rest += 1;
        let rate = |s: &Self, i: usize| {
            let q = s.queues[i].as_ref()?;
            Some(q.prio.as_ref()?.0)
        };
        let Some(own) = rate(self, new).filter(|&r| r > 0) else {
            return;
        };
        let o = self.orders[new];
        let mut level: Vec<usize> = self
            .by_price
            .level(o.side, o.px)
            .iter()
            .map(|r| r.0 as usize)
            .collect();
        level.sort_unstable_by_key(|&r| std::cmp::Reverse(self.rested_at[r]));
        let shared = self.cfg.impact || self.cfg.flow == Flow::Shared;
        let Some(mut q) = self.queues[new].take() else {
            return;
        };
        for r in level {
            let paid = rate(self, r).unwrap_or(0);
            let Some(older) = self.queues[r].as_mut() else {
                break;
            };
            if !q.outbids(own, older, paid, ts_ns) {
                if shared {
                    q.stay_behind(older);
                }
                break;
            }
            if shared {
                q.went_ahead_of(older);
            }
            self.rested_at.swap(new, r);
        }
        self.queues[new] = Some(q);
    }

    /// The historical orders at the back of `q`'s level that a new order
    /// paying `own` goes ahead of: those placed less than
    /// [`ALO_PRIORITY_WINDOW_NS`] before `ts_ns` that paid less, front
    /// first, with the sizes `q` counts and the block times of their adds.
    fn outbid(
        &self,
        book: &Book,
        q: &Queue,
        ts_ns: u64,
        own: u64,
        rates: &FxHashMap<u64, u64>,
    ) -> Vec<(u64, u64, u64)> {
        let young = self.recent_adds.get_or_init(|| {
            self.young
                .iter()
                .filter(|&&(t, _)| alo_window_open(t, ts_ns))
                .map(|&(t, o)| (o, t))
                .collect()
        });
        let level: Vec<(u64, u64)> = book
            .iter_level_orders(q.side, q.px)
            .filter(|(o, _)| q.ahead_oids.contains(o))
            .map(|(o, s)| {
                (
                    o,
                    if self.cfg.impact {
                        self.effective(o, s)
                    } else {
                        s.0
                    },
                )
            })
            .collect();
        let keep = level.len()
            - outbid_tail(
                level.iter().rev().map(|&(o, _)| o),
                own,
                |o| young.contains_key(&o),
                rates,
            );
        level[keep..]
            .iter()
            .map(|&(o, s)| (o, s, young[&o]))
            .collect()
    }

    /// Size of a historical order left after hypothetical takers (impact
    /// mode).
    fn effective(&self, oid: u64, sz: Sz) -> u64 {
        sz.0 - self.taken.get(&oid).copied().unwrap_or(0)
    }

    /// Only a replacement on the other side can cross the hidden order.
    fn hidden_opposite(&self, book: &Book, id: OrderId) -> Option<(u64, Px, Sz)> {
        let i = id.0 as usize;
        let oid = self.hidden[i]?;
        let (side, px, sz) = book.order(oid)?;
        (side != self.orders[i].side).then_some((oid, px, sz))
    }

    /// Best visible price with size left after hypothetical takers.
    fn effective_best(&self, book: &Book, side: Side, hidden: Option<u64>) -> Option<Px> {
        book.levels_best_first(side)
            .find(|&(px, _)| {
                book.iter_level_orders(side, px)
                    .any(|(oid, s)| Some(oid) != hidden && self.effective(oid, s) > 0)
            })
            .map(|(px, _)| px)
    }

    /// Whether post-only order `id` would cross the book as it stands.
    fn alo_crosses(&self, book: &Book, id: OrderId) -> bool {
        let o = self.orders[id.0 as usize];
        let opp = |side| match side {
            Side::Bid => Side::Ask,
            Side::Ask => Side::Bid,
        };
        let hidden = self.hidden_opposite(book, id);
        let best = if self.cfg.impact || hidden.is_some() {
            self.effective_best(book, opp(o.side), hidden.map(|h| h.0))
        } else {
            match o.side {
                Side::Bid => book.best_ask(),
                Side::Ask => book.best_bid(),
            }
        };
        match o.side {
            Side::Bid => best.is_some_and(|a| o.px >= a),
            Side::Ask => best.is_some_and(|b| o.px <= b),
        }
    }

    fn place_alo(&mut self, book: &Book, b: &Batch, id: OrderId) {
        self.orders[id.0 as usize].live_block = b.block;
        let o = self.orders[id.0 as usize];
        if self.alo_crosses(book, id) {
            self.orders[id.0 as usize].status = Status::Rejected;
        } else {
            self.rest(book, id, o.sz, b.ts_ns);
        }
    }

    fn place_taker(&mut self, book: &Book, b: &Batch, id: OrderId) {
        self.orders[id.0 as usize].live_block = b.block;
        let o = self.orders[id.0 as usize];
        let opp = match o.side {
            Side::Bid => Side::Ask,
            Side::Ask => Side::Bid,
        };
        let hidden = self.hidden_opposite(book, id);
        let mut left = o.sz.0;
        for (px, l) in book.levels_best_first(opp) {
            let crosses = match o.side {
                Side::Bid => px <= o.px,
                Side::Ask => px >= o.px,
            };
            if left == 0 || !crosses {
                break;
            }
            let f = if self.cfg.impact {
                self.take_level(book, opp, px, left, hidden.map(|h| h.0))
            } else {
                let skip = hidden
                    .filter(|&(_, p, _)| p == px)
                    .map_or(0, |(_, _, s)| s.0);
                left.min(l.total - skip)
            };
            if f == 0 {
                continue; // a level emptied by fills, not yet removed
            }
            left -= f;
            self.taker_fees = self.taker_fees.and_then(|total| {
                u128::from(px.0.unsigned_abs())
                    .checked_mul(u128::from(f))?
                    .checked_mul(u128::from(self.taker_rates[id.0 as usize]))?
                    .checked_add(total)
            });
            self.fills.push(SimFill {
                id,
                block: b.block,
                ts_ns: b.ts_ns,
                px,
                sz: Sz(f),
                liquidity: Liquidity::Taker,
            });
        }
        self.orders[id.0 as usize].filled = Sz(o.sz.0 - left);
        if left == 0 {
            self.orders[id.0 as usize].status = Status::Filled;
        } else if o.tif == Tif::Gtc {
            self.rest(book, id, Sz(left), b.ts_ns);
        } else {
            self.orders[id.0 as usize].status = Status::Expired;
        }
    }

    /// Impact mode: take up to `want` from the level at `px` on `side`, in
    /// queue order, from what hypothetical takers have left. Returns the
    /// size taken.
    fn take_level(
        &mut self,
        book: &Book,
        side: Side,
        px: Px,
        want: u64,
        hidden: Option<u64>,
    ) -> u64 {
        let mut got = 0;
        // The historical orders taken here can only be ahead of or
        // behind a resting order at this exact level.
        let resting = self.by_price.level(side, px);
        for (oid, s) in book.iter_level_orders(side, px) {
            if Some(oid) == hidden {
                continue;
            }
            let f = (want - got).min(self.effective(oid, s));
            if f == 0 {
                continue;
            }
            got += f;
            *self.taken.entry(oid).or_default() += f;
            for &r in resting {
                if let Some(q) = self.queues[r.0 as usize].as_mut() {
                    q.deplete(oid, f);
                }
            }
            if got == want {
                break;
            }
        }
        got
    }

    /// Impact mode: (size traded, size left) of `e` in the world with the
    /// hypothetical orders, and the event's change to what they have taken.
    /// A historical fill or cut takes from what the order has left there;
    /// what it cannot take is lost, not passed on.
    fn effective_sizes(&mut self, book: &Book, e: &Event) -> (u64, u64) {
        let t = self.taken.get(&e.oid).copied().unwrap_or(0);
        if t == 0 {
            return event_sizes(book, e);
        }
        match e.kind {
            EventKind::Add { .. } => (0, 0),
            EventKind::Fill { before, after } | EventKind::Resize { before, after } => {
                // The observer runs before Book::apply checks the event.
                // A stale size below what our taker took is a bad fill,
                // not an unsigned size to subtract from.
                let Some(eff_before) = before.0.checked_sub(t) else {
                    return (0, 0);
                };
                let eff_after = eff_before.saturating_sub(before.0.saturating_sub(after.0));
                let t = after.0 - eff_after;
                if t == 0 {
                    self.taken.remove(&e.oid);
                } else {
                    self.taken.insert(e.oid, t);
                }
                let left = eff_before - eff_after;
                let traded = if matches!(e.kind, EventKind::Fill { .. }) {
                    left
                } else {
                    0
                };
                (traded, left)
            }
            EventKind::Remove { reason } => {
                self.taken.remove(&e.oid);
                let eff = book.size_of(e.oid).map_or(0, |s| s.0) - t;
                (if reason == RemoveReason::Fill { eff } else { 0 }, eff)
            }
        }
    }

    fn record_fill(&mut self, slot: usize, filled: u64, e: &Event) -> bool {
        let id = self.resting[slot];
        let order = &mut self.orders[id.0 as usize];
        order.filled.0 += filled;
        self.fills.push(SimFill {
            id,
            block: self.block,
            ts_ns: e.ts_ns,
            px: order.px,
            sz: Sz(filled),
            liquidity: Liquidity::Maker,
        });
        let done = self.queues[id.0 as usize]
            .as_ref()
            .is_some_and(|q| q.remaining == 0);
        if done {
            order.status = Status::Filled;
            self.resting.swap_remove(slot);
            if let Some(moved) = self.resting.get(slot) {
                self.slots[moved.0 as usize] = slot;
            }
            self.stop_following(id);
        }
        done
    }

    /// `id` no longer rests: no event can reach its queue.
    fn stop_following(&mut self, id: OrderId) {
        let o = &self.orders[id.0 as usize];
        self.by_price.remove(o.side, o.px, id);
        if let Some(q) = self.queues[id.0 as usize].as_mut() {
            q.retire();
        }
    }

    /// Offer the event to the queue of the resting order `id`. Returns what
    /// it fills.
    fn offer(
        &mut self,
        id: OrderId,
        e: &Event,
        (traded, left): (u64, u64),
        pool: Option<&mut u64>,
    ) -> u64 {
        let queue = self.queues[id.0 as usize]
            .as_mut()
            .expect("resting orders have a queue");
        let owed = queue.owed;
        let filled = queue.on_flow(e, traded, left, pool);
        if owed == 0 && queue.owed > 0 {
            self.owing.push(id);
        }
        filled
    }

    /// The event's flow goes to the resting orders it reaches in price then
    /// time priority, each lot to one order.
    fn on_event_shared(&mut self, e: &Event, sizes: (u64, u64)) {
        let mut pool = lots_offered(e, sizes.0);
        let mut order = std::mem::take(&mut self.share_order);
        order.clear();
        self.by_price.reached(e, sizes.0, |id| order.push(id));
        if order.len() > 1 {
            // Each resting order has its own place in time, so no ties.
            order.sort_unstable_by_key(|id| {
                let o = &self.orders[id.0 as usize];
                priority_key(o.side, o.px, self.rested_at[id.0 as usize])
            });
        }
        for &id in &order {
            let filled = self.offer(id, e, sizes, Some(&mut pool));
            if filled > 0 {
                self.record_fill(self.slots[id.0 as usize], filled, e);
            }
        }
        // The historical taker would have traded with our makers before
        // resting. Only the unused pool joins its level in the impact book.
        if let (true, EventKind::Add { sz, .. }) = (self.cfg.impact, e.kind) {
            let used = sz.0 - pool;
            if used > 0 {
                self.taken.insert(e.oid, used);
                // Same-price queues on the incoming side just observed
                // the full add, regardless of the order of visits.
                for id in &order {
                    if let Some(q) = &mut self.queues[id.0 as usize] {
                        if q.side == e.side {
                            q.deplete(e.oid, used);
                        }
                    }
                }
            }
        }
        self.share_order = order;
    }

    /// Retire immediately so a duplicate cancel still misses. Slots stay
    /// valid until the cancel phase finishes, when survivors move once.
    fn cancel_slot(&mut self, id: OrderId) -> Option<usize> {
        let o = &mut self.orders[id.0 as usize];
        if o.status != Status::Resting {
            o.cancel_missed = true;
            return None;
        }
        o.status = Status::Canceled;
        self.stop_following(id);
        Some(self.slots[id.0 as usize])
    }

    /// Remove a single order and repair the slots that moved.
    fn apply_cancel(&mut self, id: OrderId) {
        if let Some(slot) = self.cancel_slot(id) {
            self.remove_slot(slot);
        }
    }

    fn remove_slot(&mut self, slot: usize) {
        self.resting.remove(slot);
        for (i, r) in self.resting.iter().enumerate().skip(slot) {
            self.slots[r.0 as usize] = i;
        }
    }

    fn run_cancels(&mut self, b: &Batch) {
        let cancels = self.take_due(b, |_, a| matches!(a, Action::Cancel(_)));
        if let [Action::Cancel(id)] = cancels.as_slice() {
            self.apply_cancel(*id);
            return;
        }
        let mut first = self.resting.len();
        for a in cancels {
            if let Action::Cancel(id) = a {
                if let Some(slot) = self.cancel_slot(id) {
                    first = first.min(slot);
                }
            }
        }
        self.compact_resting(first);
    }

    fn compact_resting(&mut self, first: usize) {
        let mut keep = first;
        for i in first..self.resting.len() {
            let id = self.resting[i];
            if self.orders[id.0 as usize].status == Status::Resting {
                self.resting[keep] = id;
                self.slots[id.0 as usize] = keep;
                keep += 1;
            }
        }
        self.resting.truncate(keep);
    }
}

impl Observer for State {
    fn on_phase(&mut self, book: &Book, b: &Batch, phase: Class) {
        self.block = b.block;
        if self.pending.is_empty() {
            return;
        }
        // The optimistic bound: fresh post-only placements run ahead of the
        // recorded post-only adds of the block's first batch.
        if self.first_in_block && b.nth == 0 && phase == Class::Maker {
            // One that would cross there waits for the last batch.
            let first = self.take_due(b, |s, a| match a {
                Action::Place(id) => {
                    s.orders[id.0 as usize].tif == Tif::Alo && !s.alo_crosses(book, id)
                }
                _ => false,
            });
            if !first.is_empty() {
                self.run_order_actions(book, b, &first);
            }
            self.recent_adds.take();
        }
        // Every other hypothetical action joins the last batch of its block.
        if self.pending.is_empty() || !b.last {
            return;
        }
        let is = |tif_alo: bool| {
            move |s: &Self, a: Action| match a {
                Action::Place(id) | Action::Modify { new: id, .. } => {
                    (s.orders[id.0 as usize].tif == Tif::Alo) == tif_alo
                }
                Action::Cancel(_) => false,
            }
        };
        match phase {
            Class::Cancel => {
                let alos = self.take_due(b, is(true));
                if !alos.is_empty() {
                    self.run_order_actions(book, b, &alos);
                }
                self.recent_adds.take();
                if self.cfg.cancel_timing == CancelTiming::BeforeTakers {
                    self.run_cancels(b);
                }
            }
            Class::Taker => {
                self.rank_takers(book, b);
                if !self.takers_go_last(b) {
                    self.run_takers(book, b);
                }
            }
            // From the fee launch, takers that pay nothing run after the
            // batch's historical takers instead (`on_batch_end`).
            Class::Lead | Class::Maker => {}
        }
    }

    fn on_event(&mut self, book: &Book, e: &Event) {
        if !self.outranked.is_empty() {
            self.run_outranked(book, e.seq);
        }
        if self.prio.is_some() {
            while self
                .young
                .front()
                .is_some_and(|&(t, _)| !alo_window_open(t, e.ts_ns))
            {
                self.young.pop_front();
            }
            if matches!(e.kind, EventKind::Add { .. }) {
                self.young.push_back((e.ts_ns, e.oid));
            }
        }
        if self.resting.is_empty() {
            // Taker depletion still follows resizes and removals even
            // when there are no hypothetical makers to receive flow.
            if self.cfg.impact && !self.taken.is_empty() {
                self.effective_sizes(book, e);
            }
            return;
        }
        if self.cfg.impact {
            let sizes = self.effective_sizes(book, e);
            self.on_event_shared(e, sizes);
            return;
        }
        let sizes = event_sizes(book, e);
        if self.cfg.flow == Flow::Shared {
            self.on_event_shared(e, sizes);
            return;
        }
        // Fills are recorded in the order of `resting`, so visit the
        // orders the event can reach in that order.
        let mut reached = std::mem::take(&mut self.reached);
        reached.clear();
        self.by_price
            .reached(e, sizes.0, |id| reached.push(self.slots[id.0 as usize]));
        reached.sort_unstable();
        let mut at = 0;
        while let Some(&slot) = reached.get(at) {
            let filled = self.offer(self.resting[slot], e, sizes, None);
            if filled > 0 && self.record_fill(slot, filled, e) {
                // The last resting order took the place of the filled one.
                // If the event reaches it too, it is next.
                let last = self.resting.len();
                if slot != last && reached.last() == Some(&last) {
                    reached.pop();
                    continue;
                }
            }
            at += 1;
        }
        self.reached = reached;
    }

    fn on_batch_end(&mut self, book: &Book, b: &Batch) {
        while let Some((_, id)) = self.outranked.pop_front() {
            self.place_taker(book, b, id);
        }
        if self.takers_go_last(b) && b.last && !self.pending.is_empty() {
            self.run_takers(book, b);
        }
        let after_takers = self.cfg.cancel_timing == CancelTiming::AfterTakers;
        if after_takers && b.last && !self.pending.is_empty() {
            self.run_cancels(b);
        }
    }

    fn on_block_end(&mut self, _book: &Book, block: &Block) {
        note_block_time(&mut self.times, block.ts_ns);
        // Ending a block does nothing to a queue that is owed nothing.
        for id in self.owing.drain(..) {
            if let Some(q) = self.queues[id.0 as usize].as_mut() {
                q.end_block();
            }
        }
    }
}

/// Result of [`validate_queue_model`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Validation {
    /// Historical orders that traded and got a twin.
    pub orders: u64,
    /// Their trades.
    pub trades: u64,
    /// Blocks checked.
    pub blocks: u64,
    /// Orders left out: resized or removed by a match-time cancel, which a
    /// hypothetical order in their place would not be.
    pub excluded: u64,
    /// Twins whose fills differ from history at the end of a block (first
    /// few, readable).
    pub mismatches: Vec<String>,
    /// Number of such differences.
    pub mismatch_count: u64,
    /// Queue anomalies over all twins.
    pub anomalies: u64,
}

/// Scan back to each add so a later use of an ID cannot qualify or
/// disqualify the order that previously held it. The IDs left at the
/// beginning belong to the initial book.
fn twin_candidates(events: &[Event]) -> (u64, FxHashSet<u64>, FxHashSet<usize>) {
    let mut special = FxHashSet::default();
    let mut traded = FxHashSet::default();
    let mut adds = FxHashSet::default();
    let mut excluded = 0;
    for (i, e) in events.iter().enumerate().rev() {
        match e.kind {
            EventKind::Add { .. } => {
                let skip = special.remove(&e.oid);
                excluded += u64::from(skip);
                if traded.remove(&e.oid) && !skip {
                    adds.insert(i);
                }
            }
            EventKind::Resize { .. }
            | EventKind::Remove {
                reason: RemoveReason::SystemCancel(_),
            } => {
                special.insert(e.oid);
            }
            EventKind::Fill { before, after } if before > after => {
                traded.insert(e.oid);
            }
            EventKind::Remove {
                reason: RemoveReason::Fill,
            } => {
                traded.insert(e.oid);
            }
            _ => {}
        }
    }
    traded.retain(|oid| !special.contains(oid));
    (excluded + special.len() as u64, traded, adds)
}

struct Twin {
    q: Queue,
    got: u64,
    want: u64,
    removed: bool,
    filled_out: bool,
}
fn check_twins(
    index: &mut PriceIndex<u64>,
    twins: &mut FxHashMap<u64, Twin>,
    retired: &mut Vec<(u64, Twin)>,
    v: &mut Validation,
    seq: u64,
) {
    v.blocks += 1;
    for (oid, t) in twins
        .iter_mut()
        .chain(retired.iter_mut().map(|(oid, t)| (&*oid, t)))
    {
        t.q.end_block();
        if t.got != t.want {
            v.mismatch_count += 1;
            if v.mismatches.len() < 5 {
                v.mismatches.push(format!(
                    "block ending before event {seq}: twin of {oid} filled {}, history {}",
                    t.got, t.want
                ));
            }
        }
    }
    for (_, t) in retired.drain(..) {
        v.anomalies += t.q.anomalies();
    }
    twins.retain(|oid, t| {
        if t.removed {
            if t.filled_out && t.q.remaining > 0 {
                index.remove(t.q.side, t.q.px, *oid);
            }
            v.anomalies += t.q.anomalies();
        }
        !t.removed
    });
}

/// Ground truth for the queue model. A virtual twin takes the exact queue
/// position and size of every historical order that traded. Under FIFO the
/// twin must have filled exactly as much as the historical order by the end
/// of every block, and never because of another order's trades.
///
/// # Errors
///
/// Returns [`BookError`] if an event does not apply; run reconciliation first.
pub fn validate_queue_model(start: &Book, events: &[Event]) -> Result<Validation, BookError> {
    let (excluded, traded, adds) = twin_candidates(events);
    let twin = |q| Twin {
        q,
        got: 0,
        want: 0,
        removed: false,
        filled_out: false,
    };
    let mut book = start.clone();
    let mut twins: FxHashMap<u64, Twin> = FxHashMap::default();
    let mut index = PriceIndex::default();
    let mut reached = Vec::new();
    for side in [Side::Bid, Side::Ask] {
        for (px, _) in start.levels_best_first(side) {
            for (oid, sz) in start.iter_level_orders(side, px) {
                if sz.0 > 0 && traded.contains(&oid) {
                    let (_, q) = Queue::in_place_of(start, oid, sz).expect("resting");
                    index.insert(side, px, oid);
                    twins.insert(oid, twin(q));
                }
            }
        }
    }
    let mut v = Validation {
        excluded,
        ..Validation::default()
    };
    let mut retired: Vec<(u64, Twin)> = Vec::new();
    for (i, e) in events.iter().enumerate() {
        for (_, t) in &mut retired {
            if t.filled_out {
                t.got += t.q.on_event(&book, e);
            }
        }
        // The same price and crossing rules as the simulator. Filled
        // queues can retire from the index before their block is checked.
        let (traded_lots, left) = event_sizes(&book, e);
        reached.clear();
        index.reached(e, traded_lots, |oid| reached.push(oid));
        for &oid in &reached {
            let t = twins.get_mut(&oid).expect("indexed twin");
            t.got += t.q.on_flow(e, traded_lots, left, None);
            if t.q.remaining == 0
                || (oid == e.oid
                    && matches!(e.kind, EventKind::Remove { reason } if reason != RemoveReason::Fill))
            {
                index.remove(t.q.side, t.q.px, oid);
            }
        }
        book.apply(e)?;
        if traded_lots > 0 {
            if let Some(t) = twins.get_mut(&e.oid) {
                v.orders += u64::from(t.want == 0);
                t.want += traded_lots;
                v.trades += 1;
            }
        }
        match e.kind {
            EventKind::Add { sz, .. } => {
                // A previous lifetime can still be owed lots until the
                // end of this block. Preserve its independent verdict.
                if let Some(old) = twins.remove(&e.oid) {
                    index.remove(old.q.side, old.q.px, e.oid);
                    retired.push((e.oid, old));
                }
                if sz.0 > 0 && adds.contains(&i) {
                    let (_, q) = Queue::in_place_of(&book, e.oid, sz).expect("just added");
                    index.insert(e.side, e.px, e.oid);
                    twins.insert(e.oid, twin(q));
                }
            }
            EventKind::Remove { reason } => {
                if let Some(t) = twins.get_mut(&e.oid) {
                    t.removed = true;
                    t.filled_out = reason == RemoveReason::Fill;
                }
            }
            _ => {}
        }
        // Like replay::next_block, close a height even if the next one
        // shares its timestamp. A later cancel cannot settle this block.
        let next = events.get(i + 1);
        if next.is_none_or(|n| n.ts_ns != e.ts_ns || n.block != e.block) {
            check_twins(
                &mut index,
                &mut twins,
                &mut retired,
                &mut v,
                next.map_or(u64::MAX, |n| n.seq),
            );
        }
    }
    v.anomalies += twins.values().map(|t| t.q.anomalies()).sum::<u64>();
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::ReplayConfig;

    const BID: Side = Side::Bid;
    const ASK: Side = Side::Ask;

    #[test]
    fn in_place_splits_at_the_target_in_queue_order() {
        let mut book = Book::default();
        for (id, anchor) in [(1, None), (2, None), (3, Some(2))] {
            book.add(id, BID, Px(10), Sz(id), anchor).unwrap();
        }
        let at = |id| Queue::in_place_of(&book, id, Sz(1)).unwrap().1;
        assert_eq!(at(1).behind, [(3, 3), (2, 2)]);
        assert_eq!(at(3).ahead(), Sz(1));
        assert_eq!(at(3).behind, [(2, 2)]);
        assert_eq!(at(2).ahead(), Sz(4));
        assert_eq!(at(2).behind, [] as [(u64, u64); 0]);
    }

    struct Ev(Vec<Event>);

    impl Ev {
        fn push(&mut self, ts: u64, oid: u64, side: Side, px: i64, kind: EventKind, class: Class) {
            let seq = self.0.len() as u64;
            self.0.push(Event {
                ts_ns: ts,
                block: None,
                seq,
                oid,
                side,
                px: Px(px),
                kind,
                class,
            });
        }
        fn add(&mut self, ts: u64, oid: u64, side: Side, px: i64, sz: u64) {
            let k = EventKind::Add {
                sz: Sz(sz),
                insert_before: None,
            };
            self.push(ts, oid, side, px, k, Class::Maker);
        }
        fn fill(&mut self, ts: u64, oid: u64, side: Side, px: i64, before: u64, after: u64) {
            let k = EventKind::Fill {
                before: Sz(before),
                after: Sz(after),
            };
            self.push(ts, oid, side, px, k, Class::Taker);
        }
        /// An order that is not post-only comes to rest.
        fn rests(&mut self, ts: u64, oid: u64, side: Side, px: i64, sz: u64) {
            let k = EventKind::Add {
                sz: Sz(sz),
                insert_before: None,
            };
            self.push(ts, oid, side, px, k, Class::Taker);
        }
        /// A removal. A fill's removal and a cancel by the matching engine
        /// are side effects of the takers; any other cancel is its owner's.
        fn gone(&mut self, ts: u64, oid: u64, side: Side, px: i64, reason: RemoveReason) {
            let class = match reason {
                RemoveReason::Fill | RemoveReason::SystemCancel(_) => Class::Taker,
                RemoveReason::Cancel | RemoveReason::Unknown => Class::Cancel,
            };
            self.push(ts, oid, side, px, EventKind::Remove { reason }, class);
        }
    }

    fn sim(ev: &[Event], latency: u64, timing: CancelTiming) -> Simulator<'_> {
        let r = Replay::new(Book::default(), ev, ReplayConfig::default());
        Simulator::unverified(
            r,
            SimConfig {
                latency: NonZeroU64::new(latency).unwrap(),
                cancel_timing: timing,
                ..SimConfig::default()
            },
        )
    }

    fn step(s: &mut Simulator<'_>) -> Block {
        s.step().unwrap().unwrap()
    }

    #[test]
    fn an_overfull_priority_add_returns_the_book_error() {
        let mut e = Ev(Vec::new());
        e.add(1, 1, BID, 100, u64::MAX);
        e.push(
            2,
            2,
            BID,
            100,
            EventKind::Add {
                sz: Sz(1),
                insert_before: Some(1),
            },
            Class::Maker,
        );
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
        s.submit(BID, Px(100), Sz(1), Tif::Alo);
        step(&mut s);
        assert_eq!(
            s.step(),
            Some(Err(ReplayError::Book {
                seq: 1,
                err: BookError::Capacity,
            }))
        );
        assert!(s.step().is_none());
        assert!(s.suspend().is_none());
    }

    #[test]
    fn extreme_latency_keeps_the_order_pending() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 100, 2);
        e.add(20, 2, BID, 100, 1);
        e.add(30, 3, BID, 100, 5);
        let mut s = sim(&e.0, u64::MAX, CancelTiming::BeforeTakers);
        assert_eq!(s.effective_block(), u64::MAX - 1);
        step(&mut s);
        step(&mut s);
        let id = s.submit(BID, Px(99), Sz(1), Tif::Alo);
        assert_eq!(s.order(id).live_block, u64::MAX);
        step(&mut s);
        assert_eq!(s.order(id).status, Status::Pending);
    }

    /// One simulation over the events, and the same events cut at every
    /// block boundary into two windows joined by suspend and resume, give
    /// the same fills, orders, queue and book: a pending order, a resting
    /// one with queue ahead, and fills in both windows.
    #[test]
    fn suspend_and_resume_give_the_same_run_as_one_window() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 100, 2);
        e.add(20, 2, BID, 100, 1);
        e.add(30, 3, BID, 100, 5);
        e.fill(40, 1, BID, 100, 2, 1);
        e.gone(50, 2, BID, 100, RemoveReason::Cancel);
        e.gone(60, 1, BID, 100, RemoveReason::Fill);
        e.fill(60, 3, BID, 100, 5, 1);
        e.add(70, 4, ASK, 101, 4);
        e.fill(80, 4, ASK, 101, 4, 1);
        let act = |s: &mut Simulator<'_>, done: u64| match done {
            1 => {
                s.submit(BID, Px(100), Sz(3), Tif::Alo);
            }
            3 => {
                s.submit(ASK, Px(101), Sz(2), Tif::Alo);
            }
            _ => {}
        };
        let whole = {
            let mut s = sim(&e.0, 2, CancelTiming::BeforeTakers);
            while s.step().is_some() {
                let done = s.replay().blocks_done();
                act(&mut s, done);
            }
            s
        };
        let blocks = whole.replay().blocks_done();
        let starts: Vec<usize> = {
            let mut s = sim(&e.0, 2, CancelTiming::BeforeTakers);
            std::iter::from_fn(|| s.step().map(|b| b.unwrap().end)).collect()
        };
        for &cut in &starts[..starts.len() - 1] {
            let (a, b) = e.0.split_at(cut);
            let mut s = sim(a, 2, CancelTiming::BeforeTakers);
            while s.step().is_some() {
                let done = s.replay().blocks_done();
                act(&mut s, done);
            }
            let carry = s.suspend().expect("finished");
            let mut s = Simulator::resume(carry, b);
            while s.step().is_some() {
                let done = s.replay().blocks_done();
                act(&mut s, done);
            }
            assert_eq!(s.replay().blocks_done(), blocks);
            assert_eq!(s.fills(), whole.fills(), "cut at event {cut}");
            assert_eq!(s.orders(), whole.orders());
            assert_eq!(s.book().snapshot(), whole.book().snapshot());
        }
        assert_ne!(whole.fills().len(), 0);
        let s = sim(&e.0, 2, CancelTiming::BeforeTakers);
        assert!(s.suspend().is_none(), "events left");
    }

    #[test]
    fn queue_ahead_is_consumed_before_we_fill() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 100, 2); // block 0: A rests
        e.add(20, 2, BID, 100, 1); // block 1: B rests; we join after B
        e.add(30, 3, BID, 100, 5); // block 2: C joins behind us
        e.fill(40, 1, BID, 100, 2, 1); // block 3: A partially filled
        e.gone(50, 2, BID, 100, RemoveReason::Cancel); // block 4: B cancels
        e.gone(60, 1, BID, 100, RemoveReason::Fill); // block 5: A filled
        e.fill(60, 3, BID, 100, 5, 1); // same block: C hit for 4, we take 3
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
        step(&mut s);
        let id = s.submit(BID, Px(100), Sz(3), Tif::Alo);
        assert_eq!(s.order(id).live_block, 1);
        step(&mut s);
        let pos = |s: &Simulator<'_>| s.queue_position(id).unwrap().ahead.0;
        assert_eq!(pos(&s), 3);
        step(&mut s);
        assert_eq!(pos(&s), 3, "C is behind us");
        step(&mut s);
        assert_eq!(pos(&s), 2);
        step(&mut s);
        assert_eq!(pos(&s), 1, "a cancel ahead moves us up");
        assert_eq!(s.fills(), &[]);
        step(&mut s);
        assert_eq!(s.order(id).status, Status::Filled);
        assert_eq!(
            s.fills(),
            &[SimFill {
                id,
                block: 5,
                ts_ns: 60,
                px: Px(100),
                sz: Sz(3),
                liquidity: Liquidity::Maker
            }]
        );
        assert_eq!(s.anomalies(), 0);
    }

    /// An order that could take and comes to rest at a price that crosses
    /// ours would have traded with us first: the size it rests with fills
    /// us, at our price. A post-only order would have been rejected, so it
    /// fills nothing. `px` and `sz` are the bid that rests against our ask
    /// of 3 at 100. Returns what we filled and at which prices.
    fn bid_rests_against_our_ask(post_only: bool, px: i64, sz: u64) -> (Sz, Vec<Px>) {
        let mut e = Ev(Vec::new());
        e.add(10, 1, ASK, 100, 2); // block 0: A rests at 100
        e.add(20, 2, BID, 90, 1); // block 1: we join behind A
        e.gone(30, 1, ASK, 100, RemoveReason::Cancel); // block 2: A cancels
        if post_only {
            e.add(40, 3, BID, px, sz); // block 3: the bid rests
        } else {
            e.rests(40, 3, BID, px, sz);
        }
        e.add(50, 4, BID, 90, 1); // block 4
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
        step(&mut s);
        let id = s.submit(ASK, Px(100), Sz(3), Tif::Alo);
        while let Some(block) = s.step() {
            block.unwrap();
        }
        assert_eq!(s.anomalies(), 0);
        (s.order(id).filled, s.fills().iter().map(|f| f.px).collect())
    }

    /// A twin of a historical order, with that order hidden: its own fills
    /// never fill the twin, and it is never counted ahead of it. The twin
    /// fills only on trades the data shows behind it or through its price.
    #[test]
    fn a_replacing_order_ignores_the_order_it_hides() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 100, 2); // block 0: A rests
        e.add(20, 2, BID, 100, 3); // block 1: R, the order held out
        e.add(30, 3, BID, 100, 4); // block 2: C behind R
        e.gone(40, 1, BID, 100, RemoveReason::Fill); // block 3: A filled
        e.fill(40, 2, BID, 100, 3, 1); // same block: the taker stops in R
        e.gone(50, 2, BID, 100, RemoveReason::Fill); // block 4: R filled out
        e.fill(50, 3, BID, 100, 4, 3); // same block: the taker reaches C
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
        step(&mut s);
        let id = s.submit_replacing(2, BID, Px(100), Sz(3), Tif::Alo);
        step(&mut s);
        let ahead = s.queue_position(id).unwrap().ahead;
        assert_eq!(ahead, Sz(2), "A only: R itself is not ahead");
        step(&mut s);
        step(&mut s);
        assert_eq!(s.order(id).filled, Sz(0), "R's own fill is hidden");
        assert_eq!(s.queue_position(id).unwrap().ahead, Sz(0));
        step(&mut s);
        // R's last fill is hidden too; C's fill of 1 is behind the twin.
        assert_eq!(s.order(id).filled, Sz(1));
        // A plain twin, without hiding, counts R ahead of it.
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
        step(&mut s);
        let id = s.submit(BID, Px(100), Sz(3), Tif::Alo);
        step(&mut s);
        assert_eq!(s.queue_position(id).unwrap().ahead, Sz(5));
    }

    #[test]
    fn a_replacement_cannot_cross_or_take_its_hidden_order() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, ASK, 100, 4);
        e.add(10, 2, ASK, 101, 2);
        e.add(10, 3, ASK, 101, 3);
        for impact in [false, true] {
            let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
            s.st.cfg.impact = impact;
            let rests = s.submit_replacing(1, BID, Px(100), Sz(1), Tif::Alo);
            let rejects = s.submit_replacing(2, BID, Px(101), Sz(1), Tif::Alo);
            let ioc = s.submit_replacing(1, BID, Px(101), Sz(6), Tif::Ioc);
            let plain = s.submit(BID, Px(100), Sz(4), Tif::Ioc);
            step(&mut s);
            assert_eq!(s.order(rests).status, Status::Resting);
            assert_eq!(s.order(rejects).status, Status::Rejected);
            assert_eq!(s.order(ioc).filled, Sz(5));
            assert_eq!(s.fills()[0].px, Px(101));
            assert_eq!(s.order(plain).filled, Sz(4));
            assert_eq!(s.book().size_of(1), Some(Sz(4)));
        }
    }

    #[test]
    fn hiding_one_order_preserves_the_rest_of_its_level() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 100, 4);
        e.add(10, 2, BID, 100, 2);
        for impact in [false, true] {
            let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
            s.st.cfg.impact = impact;
            let alo = s.submit_replacing(1, ASK, Px(100), Sz(1), Tif::Alo);
            let gtc = s.submit_replacing(1, ASK, Px(100), Sz(6), Tif::Gtc);
            step(&mut s);
            assert_eq!(s.order(alo).status, Status::Rejected);
            assert_eq!(s.order(gtc).filled, Sz(2));
            assert_eq!(s.queue_position(gtc).unwrap().remaining, Sz(4));
        }
    }

    #[test]
    fn a_taker_that_rests_through_our_price_fills_us() {
        let at_ours = vec![Px(100)];
        assert_eq!(
            bid_rests_against_our_ask(false, 100, 2),
            (Sz(2), at_ours.clone())
        );
        assert_eq!(
            bid_rests_against_our_ask(false, 101, 2),
            (Sz(2), at_ours.clone())
        );
        assert_eq!(bid_rests_against_our_ask(false, 101, 5), (Sz(3), at_ours));
        // A bid below our ask does not reach us.
        assert_eq!(bid_rests_against_our_ask(false, 99, 5), (Sz(0), vec![]));
    }

    #[test]
    fn a_post_only_order_that_rests_through_our_price_does_not_fill_us() {
        assert_eq!(bid_rests_against_our_ask(true, 100, 5), (Sz(0), vec![]));
        assert_eq!(bid_rests_against_our_ask(true, 101, 5), (Sz(0), vec![]));
    }

    /// Show one historical event to a queue, then apply it to the book.
    fn feed(q: &mut Queue, book: &mut Book, e: &Event) -> u64 {
        let filled = q.on_event(book, e);
        book.apply(e).unwrap();
        filled
    }

    #[test]
    fn audit_deferred_flow_across_batches_does_not_wrap() {
        let mut book = Book::default();
        book.add(1, BID, Px(100), Sz(1), None).unwrap();
        let mut q = Queue::join_back(&book, BID, Px(100), Sz(3));
        let mut events = Ev(Vec::new());
        // Each batch fits the level. Total turnover in the block exceeds u64.
        for (oid, size) in [(2, u64::MAX - 1), (3, 2)] {
            events.add(20, oid, BID, 100, size);
            events.gone(20, oid, BID, 100, RemoveReason::Fill);
        }
        for e in &events.0 {
            assert_eq!(feed(&mut q, &mut book, e), 0);
        }
        events.gone(20, 1, BID, 100, RemoveReason::SystemCancel(12));
        assert_eq!(feed(&mut q, &mut book, events.0.last().unwrap()), 3);
        assert_eq!(q.remaining(), Sz(0));
    }

    /// Size that traded behind our order stays owed until every order ahead
    /// of it is gone. With two orders ahead, the engine's cancel of the
    /// first settles nothing; its cancel of the second does.
    #[test]
    fn owed_size_waits_for_every_order_ahead() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 100, 2); // A
        e.add(10, 2, BID, 100, 4); // B; our order of 3 joins behind B
        e.add(10, 3, BID, 100, 5); // C, behind us
        e.fill(20, 3, BID, 100, 5, 3); // C trades 2 past A, B and us
        e.gone(20, 1, BID, 100, RemoveReason::SystemCancel(12));
        e.gone(20, 2, BID, 100, RemoveReason::SystemCancel(12));
        let mut book = Book::default();
        book.apply(&e.0[0]).unwrap();
        book.apply(&e.0[1]).unwrap();
        let mut q = Queue::join_back(&book, BID, Px(100), Sz(3));
        let state = |q: &Queue| (q.ahead(), q.owed(), q.remaining());
        assert_eq!(state(&q), (Sz(6), Sz(0), Sz(3)));
        assert_eq!(feed(&mut q, &mut book, &e.0[2]), 0);
        assert_eq!(feed(&mut q, &mut book, &e.0[3]), 0);
        assert_eq!(state(&q), (Sz(6), Sz(2), Sz(3)), "C's trade is owed");
        assert_eq!(feed(&mut q, &mut book, &e.0[4]), 0, "B is still ahead");
        assert_eq!(state(&q), (Sz(4), Sz(2), Sz(3)));
        // Had the block ended here, the trade would be an anomaly.
        let mut early = q.clone();
        early.end_block();
        assert_eq!(
            (early.owed(), early.remaining(), early.anomalies()),
            (Sz(0), Sz(3), 1)
        );
        assert_eq!(feed(&mut q, &mut book, &e.0[5]), 2, "nothing is ahead now");
        assert_eq!(state(&q), (Sz(0), Sz(0), Sz(1)));
        q.end_block();
        assert_eq!(q.anomalies(), 0);
    }

    /// The order ahead of ours (A) is skipped by the matching engine, which
    /// trades with the order behind us (C) and cancels A afterwards, in the
    /// same block. `engine_cancels_a` says whether the data shows that
    /// cancel. Returns what our order of 3 filled, the size still owed to
    /// it and the anomalies, after the block.
    fn skipped_ahead(engine_cancels_a: bool) -> (Sz, Sz, u64) {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 100, 2); // block 0: A rests
        e.add(20, 2, ASK, 200, 1); // block 1: we join behind A
        e.add(30, 3, BID, 100, 5); // block 2: C joins behind us
        e.fill(40, 3, BID, 100, 5, 3); // block 3: C trades 2, A does not
        if engine_cancels_a {
            // 12 is Oxford's status id for a self-trade cancel.
            e.gone(40, 1, BID, 100, RemoveReason::SystemCancel(12));
        }
        e.add(50, 4, ASK, 200, 1); // block 4
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
        step(&mut s);
        let id = s.submit(BID, Px(100), Sz(3), Tif::Alo);
        step(&mut s);
        step(&mut s);
        assert_eq!(s.queue_position(id).unwrap().ahead, Sz(2));
        let b = step(&mut s);
        assert_eq!((b.ts_ns, b.batches), (40, 1));
        let owed = s.st.queues[id.0 as usize].as_ref().unwrap().owed();
        let out = (s.order(id).filled, owed, s.anomalies());
        step(&mut s);
        assert_eq!(s.order(id).filled, out.0, "nothing is settled later");
        assert_eq!(s.anomalies(), out.2);
        out
    }

    /// A trade behind us with size still ahead is ours once the engine
    /// cancels the order it skipped, and only then.
    #[test]
    fn a_trade_behind_us_fills_us_when_the_engine_cancels_the_order_ahead() {
        assert_eq!(skipped_ahead(true), (Sz(2), Sz(0), 0));
    }

    /// Without that cancel the trade breaks time priority. It is counted,
    /// never filled, and not carried into the next block.
    #[test]
    fn a_trade_behind_us_with_no_reason_is_an_anomaly() {
        assert_eq!(skipped_ahead(false), (Sz(0), Sz(0), 1));
    }

    #[test]
    fn queue_validation_checks_no_blocks_for_an_empty_stream() {
        assert_eq!(
            validate_queue_model(&Book::default(), &[]).unwrap().blocks,
            0
        );
    }

    #[test]
    fn queue_validation_settles_owed_size_only_within_one_height() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 100, 2);
        e.add(10, 2, BID, 100, 3);
        e.fill(20, 2, BID, 100, 3, 1);
        e.gone(20, 1, BID, 100, RemoveReason::SystemCancel(12));
        for (event, height) in e.0.iter_mut().zip([1, 1, 2, 2]) {
            event.block = Some(height);
        }
        // The engine cancel explains the skipped order within the block.
        let same = validate_queue_model(&Book::default(), &e.0).unwrap();
        assert_eq!(
            (same.blocks, same.anomalies, same.mismatch_count),
            (2, 0, 0)
        );

        // A cancel one height later cannot explain the earlier fill.
        e.0[3].block = Some(3);
        let later = validate_queue_model(&Book::default(), &e.0).unwrap();
        assert_eq!(
            (later.blocks, later.anomalies, later.mismatch_count),
            (3, 1, 2)
        );
    }

    /// The same two streams through the queue-model check.
    #[test]
    fn the_queue_model_check_fails_on_a_priority_break() {
        let stream = |engine_cancels_a: bool| {
            let mut e = Ev(Vec::new());
            e.add(10, 1, BID, 100, 2); // A
            e.add(20, 2, BID, 100, 3); // B, the twin under test
            e.add(30, 3, BID, 100, 5); // C
            e.fill(40, 3, BID, 100, 5, 3); // C trades ahead of A and B
            if engine_cancels_a {
                e.gone(40, 1, BID, 100, RemoveReason::SystemCancel(12));
            }
            e.fill(50, 2, BID, 100, 3, 1); // B trades 2
            e.0
        };
        // C traded with A and B ahead of it. Nothing explains it: the twins
        // of B and C are both left with owed size, and C's twin never fills.
        let v = validate_queue_model(&Book::default(), &stream(false)).unwrap();
        println!("{v:?}");
        assert_eq!((v.orders, v.trades, v.blocks, v.excluded), (2, 2, 5, 0));
        // B then trades with A still ahead, a second break: three trades
        // behind a twin end their block unexplained (two for B's twin, one
        // for C's), and the two twins end three blocks short of history.
        assert_eq!((v.anomalies, v.mismatch_count), (3, 3), "{v:?}");
        let has = |v: &Validation, m: &str| v.mismatches.iter().any(|x| x.contains(m));
        assert!(has(&v, "twin of 3 filled 0, history 2"), "{v:?}");
        // With A canceled by the engine, B's twin collects C's trade, which
        // history gave to C.
        let v = validate_queue_model(&Book::default(), &stream(true)).unwrap();
        println!("{v:?}");
        assert_eq!(v.excluded, 1, "A is not a plain FIFO order");
        assert_eq!((v.anomalies, v.mismatch_count), (1, 4), "{v:?}");
        assert!(has(&v, "twin of 2 filled 2, history 0"), "{v:?}");
    }

    /// A twin's anomalies still count once its order is gone, and the
    /// report keeps the first five differences while it counts them all.
    #[test]
    fn the_queue_model_check_counts_a_removed_twin_and_caps_its_messages() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 100, 2); // A
        e.add(20, 2, BID, 100, 3); // B
        e.add(30, 3, BID, 100, 5); // C
        e.fill(40, 3, BID, 100, 5, 3); // C trades ahead of A and B
        e.fill(50, 2, BID, 100, 3, 1); // B trades ahead of A
        e.add(60, 4, ASK, 200, 1); // a block with nothing for the twins
        e.gone(70, 3, BID, 100, RemoveReason::Cancel); // C leaves
        let v = validate_queue_model(&Book::default(), &e.0).unwrap();
        println!("{v:?}");
        assert_eq!((v.orders, v.trades, v.blocks, v.excluded), (2, 2, 7, 0));
        // The same three anomalies as without the cancel: C's twin brings
        // its one when it is dropped, B's twin its two at the end.
        assert_eq!(v.anomalies, 3, "{v:?}");
        // C's twin is short in four block ends, B's in three.
        assert_eq!((v.mismatch_count, v.mismatches.len()), (7, 5), "{v:?}");
    }

    /// A stream in strict time priority passes, with partial fills, a
    /// cancel ahead and a fill that empties an order.
    #[test]
    fn the_queue_model_check_passes_on_fifo_fills() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 100, 2);
        e.add(10, 2, BID, 100, 3);
        e.add(10, 3, BID, 100, 5);
        e.fill(20, 1, BID, 100, 2, 1);
        e.gone(30, 1, BID, 100, RemoveReason::Cancel);
        e.fill(40, 2, BID, 100, 3, 0);
        e.gone(40, 2, BID, 100, RemoveReason::Fill);
        e.fill(40, 3, BID, 100, 5, 4);
        let v = validate_queue_model(&Book::default(), &e.0).unwrap();
        assert_eq!((v.orders, v.trades, v.blocks, v.excluded), (3, 3, 4, 0));
        assert_eq!((v.mismatch_count, v.anomalies), (0, 0), "{v:?}");
    }

    /// With Hyperliquid's order rules, a BTC bid at 90325.1 (six
    /// significant figures) never reaches the book, a modify to it leaves
    /// the original resting, and an order under $10 is rejected. Without
    /// them, the same bid rests ahead of the whole level and fills.
    #[test]
    fn order_rules_reject_what_hyperliquid_rejects() {
        let btc = Scale::for_coin("BTC").unwrap();
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 903_250, 1_000);
        e.add(10, 2, ASK, 903_260, 1_000);
        e.fill(30, 1, BID, 903_250, 1_000, 900);
        let run = |rules: bool| {
            let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
            if rules {
                s = s.with_order_rules(btc);
            }
            step(&mut s);
            let off = s.submit(BID, Px(903_251), Sz(100), Tif::Alo);
            let ok = s.submit(BID, Px(903_250), Sz(100), Tif::Alo);
            let tiny = s.submit(BID, Px(903_250), Sz(10), Tif::Alo); // $9.03
            let moved = s.modify(ok, Px(903_251), Sz(100));
            while s.step().is_some() {}
            [off, ok, tiny, moved].map(|id| s.order(id).status)
        };
        assert_eq!(
            run(true),
            [
                Status::Rejected,
                Status::Resting,
                Status::Rejected,
                Status::Rejected
            ]
        );
        let loose = run(false);
        assert_eq!(loose[0], Status::Filled, "{loose:?}");
    }

    #[test]
    fn trade_through_fills_and_alo_cross_rejects() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, ASK, 102, 4);
        e.add(20, 2, BID, 90, 1);
        e.fill(30, 1, ASK, 102, 4, 1);
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
        step(&mut s);
        let ours = s.submit(ASK, Px(101), Sz(2), Tif::Alo);
        let cross = s.submit(ASK, Px(90), Sz(1), Tif::Alo);
        step(&mut s);
        assert_eq!(s.order(cross).status, Status::Rejected);
        assert_eq!(s.queue_position(ours).unwrap().ahead, Sz(0));
        step(&mut s);
        assert_eq!(s.order(ours).status, Status::Filled);
        assert_eq!(s.fills()[0].sz, Sz(2));
    }

    #[test]
    fn latency_delays_the_order() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, ASK, 100, 5);
        e.fill(20, 1, ASK, 100, 5, 4); // block 1: trade at 100
        e.fill(30, 1, ASK, 100, 4, 3); // block 2: trade at 100
        let mut s = sim(&e.0, 2, CancelTiming::BeforeTakers);
        step(&mut s);
        let id = s.submit(ASK, Px(99), Sz(10), Tif::Alo);
        assert_eq!(s.order(id).live_block, 2);
        step(&mut s);
        assert_eq!(s.order(id).status, Status::Pending);
        step(&mut s);
        assert_eq!(s.order(id).filled, Sz(1), "only block 2's trade");
    }

    /// Audit finding 1: v0.1.1 counted latency in batches, and a block can
    /// hold several, so a delayed order could land inside the block it was
    /// waiting out. Latency counts blocks.
    #[test]
    fn latency_counts_blocks_not_batches() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, ASK, 100, 5); // block 0
        e.fill(20, 1, ASK, 100, 5, 4); // block 1, first batch: trade at 100
        e.add(20, 2, BID, 50, 1); // class drops: second batch of block 1
        e.fill(20, 1, ASK, 100, 4, 3); // block 1, second batch: trade at 100
        e.fill(30, 1, ASK, 100, 3, 2); // block 2: trade at 100
        let mut s = sim(&e.0, 2, CancelTiming::BeforeTakers);
        step(&mut s);
        let id = s.submit(ASK, Px(99), Sz(10), Tif::Alo);
        assert_eq!(s.order(id).live_block, 2);
        let b = step(&mut s);
        assert_eq!((b.ts_ns, b.batches), (20, 2));
        assert_eq!(
            s.order(id).status,
            Status::Pending,
            "two batches at one time are one block of latency"
        );
        step(&mut s);
        assert_eq!(s.order(id).filled, Sz(1), "only block 2's trade");
        assert_eq!(s.fills()[0].ts_ns, 30);
    }

    /// An action joins the last batch of its block, so it is never placed
    /// ahead of an event it could have been behind.
    #[test]
    fn actions_join_the_last_batch_of_their_block() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, ASK, 100, 5); // block 0
        e.fill(20, 1, ASK, 100, 5, 4); // block 1, first batch
        e.add(20, 2, BID, 50, 1); // block 1, second batch
        e.fill(20, 1, ASK, 100, 4, 3);
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
        step(&mut s);
        let id = s.submit(ASK, Px(99), Sz(10), Tif::Alo);
        step(&mut s);
        assert_eq!(s.order(id).live_block, 1);
        let got: Vec<_> = s.fills().iter().map(|f| (f.block, f.sz.0)).collect();
        assert_eq!(got, [(1, 1)], "live for the second batch's trade only");
    }

    /// [`Simulator::assume_first_in_block`]: a post-only order runs in the
    /// first batch of its block, so the takers of every batch reach it.
    #[test]
    fn first_in_block_joins_the_first_batch() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, ASK, 100, 5); // block 0
        e.fill(20, 1, ASK, 100, 5, 4); // block 1, first batch
        e.add(20, 2, BID, 50, 1); // block 1, second batch
        e.fill(20, 1, ASK, 100, 4, 3);
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers).assume_first_in_block();
        step(&mut s);
        let id = s.submit(ASK, Px(99), Sz(10), Tif::Alo);
        step(&mut s);
        assert_eq!(s.order(id).live_block, 1);
        assert_eq!(s.order(id).filled, Sz(2), "both batches' trades");
    }

    /// First in its block, a post-only order is ahead of the block's
    /// recorded post-only adds at its price; by default it is behind them.
    #[test]
    fn first_in_block_goes_ahead_of_the_blocks_post_only_adds() {
        let run = |first: bool| {
            let mut e = Ev(Vec::new());
            e.add(10, 1, ASK, 100, 5); // block 0
            e.add(20, 2, ASK, 99, 3); // block 1: a post-only add at our price
            e.fill(20, 2, ASK, 99, 3, 1); // and a taker for 2 of it
            let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
            if first {
                s = s.assume_first_in_block();
            }
            step(&mut s);
            let id = s.submit(ASK, Px(99), Sz(10), Tif::Alo);
            step(&mut s);
            (s.order(id).filled, s.queue_position(id).map(|q| q.ahead))
        };
        assert_eq!(run(false), (Sz(0), Some(Sz(1))), "behind the add");
        assert_eq!(run(true), (Sz(2), Some(Sz(0))), "ahead of it");
    }

    /// An order that would cross at the start of its block is not rejected
    /// there: it runs in the last batch, as without the bound.
    #[test]
    fn first_in_block_falls_back_when_the_order_would_cross() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 99, 5); // block 0: a bid at our price
        e.gone(20, 1, BID, 99, RemoveReason::Fill); // block 1, first batch: it trades away
        e.add(20, 2, ASK, 100, 1); // block 1, second batch
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers).assume_first_in_block();
        step(&mut s);
        let id = s.submit(ASK, Px(99), Sz(10), Tif::Alo);
        step(&mut s);
        assert_eq!(s.order(id).status, Status::Resting);
    }

    /// The bound moves post-only placements only: a GTC order still runs
    /// with the takers of the last batch.
    #[test]
    fn first_in_block_leaves_takers_in_the_last_batch() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, ASK, 100, 5); // block 0
        e.fill(20, 1, ASK, 100, 5, 4); // block 1, first batch
        e.add(20, 2, BID, 50, 1); // block 1, second batch
        e.fill(20, 1, ASK, 100, 4, 3);
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers).assume_first_in_block();
        step(&mut s);
        let id = s.submit(ASK, Px(99), Sz(10), Tif::Gtc);
        step(&mut s);
        assert_eq!(s.order(id).filled, Sz(1), "the second batch's trade only");
    }

    /// A cancel joins the last batch too: the takers of an earlier batch in
    /// its block still reach the order.
    #[test]
    fn a_cancel_in_a_split_block_runs_in_the_last_batch() {
        let run = |timing| {
            let mut e = Ev(Vec::new());
            e.add(10, 1, ASK, 100, 5); // block 0
            e.add(20, 2, BID, 50, 1); // block 1: we rest at 99
            e.fill(30, 1, ASK, 100, 5, 4); // block 2, first batch
            e.add(30, 3, BID, 50, 1); // block 2, second batch
            e.fill(30, 1, ASK, 100, 4, 3);
            let mut s = sim(&e.0, 1, timing);
            step(&mut s);
            let id = s.submit(ASK, Px(99), Sz(10), Tif::Alo);
            step(&mut s);
            s.cancel(id);
            step(&mut s);
            *s.order(id)
        };
        let o = run(CancelTiming::BeforeTakers);
        assert_eq!((o.status, o.filled), (Status::Canceled, Sz(1)));
        let o = run(CancelTiming::AfterTakers);
        assert_eq!((o.status, o.filled), (Status::Canceled, Sz(2)));
    }

    fn cancel_race(timing: CancelTiming) -> SimOrder {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 99, 5);
        e.add(20, 2, ASK, 200, 1); // block 1: we rest at 100
        e.gone(30, 1, BID, 99, RemoveReason::Fill); // block 2: takers sweep through 100
        let mut s = sim(&e.0, 1, timing);
        step(&mut s);
        let id = s.submit(BID, Px(100), Sz(3), Tif::Alo);
        step(&mut s);
        s.cancel(id);
        step(&mut s);
        *s.order(id)
    }

    #[test]
    fn only_a_resting_order_has_a_queue_position() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 100, 5);
        e.add(20, 2, BID, 100, 1);
        e.add(30, 3, BID, 100, 1);
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
        step(&mut s);
        let id = s.submit(BID, Px(100), Sz(3), Tif::Alo);
        assert_eq!(s.queue_position(id), None); // pending
        step(&mut s);
        // Behind order 1 and behind order 2, the post-only add of its block.
        let q = s.queue_position(id).unwrap();
        assert_eq!((q.ahead, q.remaining), (Sz(6), Sz(3)));
        s.cancel(id);
        step(&mut s);
        assert_eq!(s.order(id).status, Status::Canceled);
        assert_eq!(s.queue_position(id), None);
    }

    #[test]
    fn cancel_burst_preserves_survivor_slots_duplicates_and_delayed_actions() {
        for timing in [CancelTiming::BeforeTakers, CancelTiming::AfterTakers] {
            let mut e = Ev(Vec::new());
            for i in 1..=4 {
                e.add(i * 10, i, ASK, 200, 1);
            }
            let mut s = sim(&e.0, 1, timing);
            let ids: Vec<_> = (0..8)
                .map(|_| s.submit(BID, Px(100), Sz(1), Tif::Alo))
                .collect();
            step(&mut s);
            for i in [6, 2, 2, 0, 4] {
                s.cancel(ids[i]);
                if i == 6 || i == 0 {
                    // Keep a later cancel between actions due now.
                    s.st.pending.push((2, Action::Cancel(ids[i + 1])));
                }
            }
            step(&mut s);
            assert_eq!(s.st.resting, [ids[1], ids[3], ids[5], ids[7]]);
            for (slot, id) in s.st.resting.iter().enumerate() {
                assert_eq!(s.st.slots[id.0 as usize], slot);
            }
            for i in [0, 2, 4, 6] {
                assert_eq!(s.order(ids[i]).status, Status::Canceled);
                assert_eq!(s.order(ids[i]).cancel_missed, i == 2);
            }
            assert!(matches!(s.st.pending.as_slice(),
                [(2, Action::Cancel(a)), (2, Action::Cancel(b))] if *a == ids[7] && *b == ids[1]));
            step(&mut s);
            assert_eq!(s.st.resting, [ids[3], ids[5]]);
            let replacement = s.modify(ids[3], Px(99), Sz(1));
            step(&mut s);
            assert_eq!(s.st.resting, [ids[5], replacement]);
            assert_eq!(s.st.slots[ids[5].0 as usize], 0);
            assert_eq!(s.st.slots[replacement.0 as usize], 1);
        }
    }

    #[test]
    fn a_second_cancel_of_one_order_is_kept() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, ASK, 200, 1);
        e.add(20, 2, ASK, 200, 1);
        e.add(30, 3, ASK, 200, 1);
        let mut s = sim(&e.0, 2, CancelTiming::BeforeTakers);
        // Both land in block 1, where the cancel runs before the GTC rests.
        let id = s.submit(BID, Px(100), Sz(3), Tif::Gtc);
        s.cancel(id);
        step(&mut s);
        s.cancel(id); // lands in block 2
        step(&mut s);
        assert_eq!(s.order(id).status, Status::Resting);
        assert!(s.order(id).cancel_missed);
        step(&mut s);
        assert_eq!(s.order(id).status, Status::Canceled);
    }

    #[test]
    fn cancels_before_takers_avoid_the_sweep() {
        let o = cancel_race(CancelTiming::BeforeTakers);
        assert_eq!((o.status, o.filled), (Status::Canceled, Sz(0)));
        let o = cancel_race(CancelTiming::AfterTakers);
        assert_eq!((o.status, o.filled), (Status::Filled, Sz(3)));
    }

    /// The node cuts block times to whole milliseconds before it takes an
    /// age (`docs/fidelity-paid.md`).
    #[test]
    fn the_priority_window_counts_whole_milliseconds() {
        let ms = 1_000_000;
        let placed = 1_000 * ms + 700_000;
        let ahead_at = |ts| {
            let mut e = Ev(Vec::new());
            e.add(placed + ms, 1, BID, 100, 3); // behind us, pays nothing
            let k = EventKind::Add {
                sz: Sz(4),
                insert_before: Some(1),
            };
            e.push(ts, 2, BID, 100, k, Class::Maker);
            let mut book = Book::default();
            let mut q = Queue::join_back(&book, BID, Px(100), Sz(1)).placed_without_fee(placed);
            for ev in &e.0 {
                feed(&mut q, &mut book, ev);
            }
            q.ahead()
        };
        assert_eq!(ahead_at(1_400 * ms - 1), Sz(4), "399 ms");
        // 399.3 ms uncut, 400 ms between the cut times.
        assert_eq!(ahead_at(1_400 * ms), Sz(0), "400 ms");
    }

    /// Our post-only order pays no priority fee: for 400 ms an add at its
    /// level that paid one (it carries `insertBefore`) goes ahead of it. After that our place is locked
    /// in.
    #[test]
    fn fee_paying_adds_jump_us_only_inside_the_window() {
        let t = 1_000_000_000;
        let mut e = Ev(Vec::new());
        e.add(t - 50, 1, BID, 100, 2); // A, ahead of us
        let prio = |e: &mut Ev, ts, oid, anchor| {
            let k = EventKind::Add {
                sz: Sz(4),
                insert_before: Some(anchor),
            };
            e.push(ts, oid, BID, 100, k, Class::Maker);
        };
        e.add(t + 50_000_000, 2, BID, 100, 3); // B, no fee: behind us
        prio(&mut e, t + 100_000_000, 3, 2); // pays, anchored on B
        prio(&mut e, t + ALO_PRIORITY_WINDOW_NS, 4, 2); // window over
        let mut book = Book::default();
        book.apply(&e.0[0]).unwrap();
        let mut q = Queue::join_back(&book, BID, Px(100), Sz(1)).placed_without_fee(t);
        for ev in &e.0[1..] {
            feed(&mut q, &mut book, ev);
        }
        assert_eq!(q.ahead(), Sz(2 + 4), "A and the add inside the window");
        // Without the window (a twin of a real order), only anchors ahead
        // of it count.
        let mut book = Book::default();
        book.apply(&e.0[0]).unwrap();
        let mut q = Queue::join_back(&book, BID, Px(100), Sz(1));
        for ev in &e.0[1..] {
            feed(&mut q, &mut book, ev);
        }
        assert_eq!(q.ahead(), Sz(2));
    }

    /// A post-only add placed by priority directly in front of an order
    /// ahead of us is ahead of us too, with or without our own window.
    #[test]
    fn a_priority_add_in_front_of_an_order_ahead_of_us_is_ahead_of_us() {
        let t = 1_000_000_000;
        let mut e = Ev(Vec::new());
        e.add(t - 50, 1, BID, 100, 2); // A, ahead of us
        let k = EventKind::Add {
            sz: Sz(4),
            insert_before: Some(1),
        };
        e.push(t + ALO_PRIORITY_WINDOW_NS, 2, BID, 100, k, Class::Maker);
        for windowed in [false, true] {
            let mut book = Book::default();
            book.apply(&e.0[0]).unwrap();
            let mut q = Queue::join_back(&book, BID, Px(100), Sz(1));
            if windowed {
                q = q.placed_without_fee(t);
            }
            feed(&mut q, &mut book, &e.0[1]);
            assert_eq!(q.ahead(), Sz(2 + 4), "windowed: {windowed}");
        }
    }

    #[test]
    fn an_empty_historical_level_still_ranks_and_charges_own_orders() {
        let mut e = Ev(Vec::new());
        e.add(1, 1, BID, 90, 1);
        e.rests(2, 2, ASK, 100, 1);
        let mut s =
            sim(&e.0, 1, CancelTiming::BeforeTakers).with_alo_priority(1, FxHashMap::default());
        let first = s.submit(BID, Px(100), Sz(1), Tif::Alo);
        s.set_alo_rate(2);
        let second = s.submit(BID, Px(100), Sz(1), Tif::Alo);
        step(&mut s);
        assert_eq!(s.alo_priority_fees(), 300);
        step(&mut s);
        assert_eq!(s.order(first).filled, Sz(0));
        assert_eq!(s.order(second).filled, Sz(1));
    }

    #[test]
    fn placement_fees_survive_cancel_and_replacement_at_a_new_rate() {
        let mut e = Ev(Vec::new());
        for t in 1..=4 {
            e.add(t, t, ASK, 200, 1);
        }
        let mut s =
            sim(&e.0, 1, CancelTiming::BeforeTakers).with_alo_priority(3, FxHashMap::default());
        step(&mut s);
        let first = s.submit(BID, Px(100), Sz(2), Tif::Alo);
        let crossing = s.submit(BID, Px(200), Sz(3), Tif::Alo);
        assert_eq!(s.try_alo_priority_fees(), Ok(0));
        step(&mut s);
        assert_eq!(s.order(crossing).status, Status::Rejected);
        assert_eq!(s.try_alo_priority_fees(), Ok(600));

        let mut s = s.with_alo_priority(5, FxHashMap::default());
        let replacement = s.modify(first, Px(101), Sz(4));
        let fresh = s.submit(BID, Px(99), Sz(1), Tif::Alo);
        step(&mut s);
        assert_eq!(s.order(replacement).status, Status::Resting);
        assert_eq!(s.try_alo_priority_fees(), Ok(600 + 495));
        s.cancel(fresh);
        s.cancel(replacement);
        step(&mut s);
        assert_eq!(s.order(fresh).status, Status::Canceled);
        assert_eq!(s.order(replacement).status, Status::Canceled);
        assert_eq!(s.fills(), []);
        assert_eq!(s.alo_priority_fees(), 600 + 495);
    }

    #[test]
    fn placement_fee_product_and_sum_overflows_stay_errors() {
        let mut e = Ev(Vec::new());
        for t in 1..=3 {
            e.add(t, t, BID, 100, 1);
        }
        for rate in [8, 4] {
            let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers)
                .with_alo_priority(rate, FxHashMap::default());
            let large = s.submit(BID, Px(1 << 62), Sz(u64::MAX), Tif::Alo);
            step(&mut s);
            assert_eq!(s.order(large).status, Status::Resting);
            if rate == 4 {
                // The first product fits. Adding another 2^64 reaches 2^128.
                assert_eq!(s.try_alo_priority_fees(), Ok(u128::from(u64::MAX) << 64));
                s.submit(BID, Px(1 << 62), Sz(1), Tif::Alo);
                step(&mut s);
            }
            assert!(s.try_alo_priority_fees().is_err());
            s.cancel(large);
            let small = s.submit(BID, Px(1), Sz(1), Tif::Alo);
            step(&mut s);
            assert_eq!(s.order(small).status, Status::Resting);
            assert!(s.try_alo_priority_fees().is_err());
        }
    }

    #[test]
    #[should_panic(expected = "ALO priority fee overflow")]
    fn legacy_placement_fee_query_panics_on_overflow() {
        let mut e = Ev(Vec::new());
        e.add(1, 1, BID, 100, 1);
        let mut s =
            sim(&e.0, 1, CancelTiming::BeforeTakers).with_alo_priority(8, FxHashMap::default());
        s.submit(BID, Px(1 << 62), Sz(u64::MAX), Tif::Alo);
        step(&mut s);
        s.alo_priority_fees();
    }

    /// Only a fresh post-only order buys priority: a GTC order and a
    /// modify replacement rank and pay as unpaid (modifies carry no rate).
    #[test]
    fn only_fresh_alo_can_buy_priority() {
        for tif in [Tif::Gtc, Tif::Alo] {
            let mut e = Ev(Vec::new());
            e.add(1, 1, BID, 100, 5);
            e.add(2, 2, ASK, 200, 2);
            e.add(3, 3, ASK, 201, 2);
            let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers)
                .with_alo_priority(100, FxHashMap::default());
            step(&mut s);
            let id = s.submit(BID, Px(100), Sz(2), tif);
            step(&mut s);
            let check = if tif == Tif::Alo {
                assert_eq!(s.alo_priority_fees(), 20_000);
                let new = s.modify(id, Px(100), Sz(1));
                step(&mut s);
                new
            } else {
                id
            };
            assert_eq!(s.queue_position(check).unwrap().ahead, Sz(5));
            assert_eq!(s.priority_effect(check).unwrap().0, Sz(0));
            assert_eq!(
                s.alo_priority_fees(),
                if tif == Tif::Alo { 20_000 } else { 0 }
            );
        }
    }

    /// The hand-calculated cases in `public_data/matching-v1.json`.
    #[test]
    fn public_matching_vectors() {
        let suite: serde_json::Value =
            serde_json::from_str(include_str!("public_data/matching-v1.json")).unwrap();
        for v in suite["cases"].as_array().unwrap() {
            let mut e = Ev(Vec::new());
            e.add(0, 1, BID, 100, 5);
            e.add(v["age_ns"].as_u64().unwrap(), 2, ASK, 101, 1);
            let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers)
                .with_alo_priority(v["rate"].as_u64().unwrap(), FxHashMap::default());
            step(&mut s);
            let tif = match v["tif"].as_str().unwrap() {
                "Alo" => Tif::Alo,
                "Gtc" => Tif::Gtc,
                "Ioc" => Tif::Ioc,
                _ => panic!(),
            };
            let id = s.submit(BID, Px(v["px"].as_i64().unwrap()), Sz(2), tif);
            step(&mut s);
            assert_eq!(v["status"], format!("{:?}", s.order(id).status), "{v}");
            assert_eq!(v["filled"], s.order(id).filled.0);
            assert_eq!(
                v["ahead"],
                serde_json::json!(s.queue_position(id).map(|q| q.ahead.0))
            );
            assert_eq!(v["fee"], serde_json::json!(s.alo_priority_fees()));
        }
    }

    /// With the rates orders paid (`replica_cmds`), a hypothetical
    /// post-only order that pays a rate goes ahead of the young tail of
    /// its level that paid less, and while its window is open an add that
    /// paid more goes ahead of it; after the window nothing passes it.
    #[test]
    fn known_rates_place_a_paying_order_in_the_sorted_tail() {
        let t = 1_000_000_000;
        let mut e = Ev(Vec::new());
        e.add(t - 1_000_000_000, 1, BID, 100, 2); // old: never jumped
        e.add(t, 2, BID, 100, 3); // young, rate 5
        e.add(t, 3, BID, 100, 4); // young, rate 0
        e.add(t + 100_000_000, 9, ASK, 200, 1); // we land here
        e.add(t + 200_000_000, 4, BID, 100, 5); // rate 20, in our window
        e.add(t + 300_000_000, 5, BID, 100, 6); // rate 1, in our window
        e.add(t + 600_000_000, 6, BID, 100, 7); // rate 99, window over
        let rates: FxHashMap<u64, u64> = [(2, 5), (4, 20), (5, 1), (6, 99)].into_iter().collect();
        let run = |own: Option<u64>| {
            let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
            if let Some(own) = own {
                s = s.with_alo_priority(own, rates.clone());
            }
            step(&mut s);
            step(&mut s);
            let id = s.submit(BID, Px(100), Sz(1), Tif::Alo);
            while s.step().is_some() {}
            let (jumped, passed) = s.priority_effect(id).unwrap();
            (
                s.queue_position(id).unwrap().ahead,
                jumped,
                passed,
                s.alo_priority_fees(),
            )
        };
        // Pays 10: goes ahead of both young orders (5 and 0), then the
        // add paying 20 passes it; the one paying 1 does not.
        assert_eq!(run(Some(10)), (Sz(2 + 5), Sz(3 + 4), Sz(5), 100 * 10));
        // Pays 3: ahead of the order paying 0, behind the one paying 5.
        assert_eq!(run(Some(3)), (Sz(2 + 3 + 5), Sz(4), Sz(5), 300));
        // Pays nothing: both paying adds in the window pass it.
        assert_eq!(run(Some(0)), (Sz(2 + 3 + 4 + 5 + 6), Sz(0), Sz(11), 0));
        // Rates unknown, no insertBefore: the lower bound, nothing passes.
        assert_eq!(run(None), (Sz(2 + 3 + 4), Sz(0), Sz(0), 0));
    }

    /// The worked example of Hyperliquid's priority fees doc: A rests with no
    /// fee, B pays and goes ahead of it 1 ms before A's 400 ms are over, and
    /// C pays more 2 ms later. The order is B, A, C: "`B` has already locked
    /// in its place in queue because `A` has been on the book for `T`, and
    /// `B` sits before `A`." Here B is ours.
    #[test]
    fn an_order_we_outbid_locks_our_place_when_its_window_ends() {
        let t = 1_000_000_000;
        let ms = 1_000_000;
        let run = |a_leaves: bool| {
            let mut e = Ev(Vec::new());
            e.add(t, 1, BID, 100, 2); // A, no fee
            e.add(t + 399 * ms, 9, ASK, 200, 1); // B (ours) lands here
            if a_leaves {
                let k = EventKind::Remove {
                    reason: RemoveReason::Cancel,
                };
                e.push(t + 400 * ms, 1, BID, 100, k, Class::Cancel);
            }
            e.add(t + 401 * ms, 3, BID, 100, 5); // C pays more than B
            let rates: FxHashMap<u64, u64> = [(1, 0), (3, 20)].into_iter().collect();
            let mut s =
                sim(&e.0, 1, CancelTiming::BeforeTakers).with_alo_priority(10, rates.clone());
            step(&mut s);
            let id = s.submit(BID, Px(100), Sz(1), Tif::Alo);
            while s.step().is_some() {}
            (
                s.priority_effect(id).unwrap(),
                s.queue_position(id).unwrap().ahead,
            )
        };
        assert_eq!(run(false), ((Sz(2), Sz(0)), Sz(0)), "A locks B in");
        assert_eq!(run(true), ((Sz(2), Sz(5)), Sz(5)), "A gone: C outbids B");
    }

    /// While our window is open, every order behind us is younger than we
    /// are, so in the window too. A fee-paying add that skips B, behind
    /// us, to go in front of C did so because B's rate is at least its
    /// own: B paid too, so both go ahead of our zero-fee order; C, which
    /// it jumped, may have paid nothing and stays behind. The pessimistic
    /// bound puts every add in the window ahead.
    #[test]
    fn a_priority_add_anchored_deeper_behind_us_takes_what_it_skipped_ahead() {
        let t = 1_000_000_000;
        let mut e = Ev(Vec::new());
        e.add(t - 50, 1, BID, 100, 2); // A, ahead of us
        e.add(t + 10_000_000, 2, BID, 100, 3); // B, behind us
        e.add(t + 20_000_000, 3, BID, 100, 3); // C, behind B
        let k = EventKind::Add {
            sz: Sz(4),
            insert_before: Some(3),
        };
        e.push(t + 100_000_000, 4, BID, 100, k, Class::Maker); // pays, before C
        e.add(t + ALO_PRIORITY_WINDOW_NS, 5, BID, 100, 7); // window over
        let run = |all_paid: bool| {
            let mut book = Book::default();
            book.apply(&e.0[0]).unwrap();
            let q = Queue::join_back(&book, BID, Px(100), Sz(1)).placed_without_fee(t);
            let mut q = if all_paid {
                q.assume_window_adds_paid()
            } else {
                q
            };
            for ev in &e.0[1..] {
                feed(&mut q, &mut book, ev);
            }
            q.ahead()
        };
        assert_eq!(run(false), Sz(2 + 3 + 4), "A, B and the add");
        assert_eq!(run(true), Sz(2 + 3 + 3 + 4), "every add in the window");
    }

    /// With rates given but missing an add the data shows jumping (its oid
    /// not in `rates`: blocks the rates don't cover, or an action the
    /// reader skips), the add is placed as without rates: the lower bound,
    /// never a place ahead of it.
    #[test]
    fn an_unpriced_priority_add_falls_back_to_the_lower_bound() {
        let t = 1_000_000_000;
        let mut e = Ev(Vec::new());
        e.add(t - 50, 1, BID, 100, 2); // A, ahead of us
        e.add(t + 10_000_000, 2, BID, 100, 3); // B, behind us
        e.add(t + 20_000_000, 3, BID, 100, 3); // C, behind B
        let k = EventKind::Add {
            sz: Sz(4),
            insert_before: Some(3),
        };
        e.push(t + 100_000_000, 4, BID, 100, k, Class::Maker); // pays, before C
        let mut book = Book::default();
        book.apply(&e.0[0]).unwrap();
        let mut q = Queue::join_back(&book, BID, Px(100), Sz(1)).placed_without_fee(t);
        q.prio = Some((0, Arc::new(FxHashMap::default())));
        for ev in &e.0[1..] {
            feed(&mut q, &mut book, ev);
        }
        assert_eq!(q.ahead(), Sz(2 + 3 + 4), "A, B and the add");
        assert_eq!(q.passed(), Sz(3 + 4));
    }

    /// A size change on an order behind us is carried when it later moves
    /// ahead.
    #[test]
    fn a_skipped_order_moves_ahead_with_its_current_size() {
        let t = 1_000_000_000;
        let mut e = Ev(Vec::new());
        e.add(t + 10_000_000, 2, BID, 100, 3); // B, behind us
        e.add(t + 20_000_000, 3, BID, 100, 3); // C, behind B
        e.push(
            t + 30_000_000,
            2,
            BID,
            100,
            EventKind::Resize {
                before: Sz(3),
                after: Sz(1),
            },
            Class::Maker,
        );
        let k = EventKind::Add {
            sz: Sz(4),
            insert_before: Some(3),
        };
        e.push(t + 100_000_000, 4, BID, 100, k, Class::Maker);
        let mut book = Book::default();
        let mut q = Queue::join_back(&book, BID, Px(100), Sz(1)).placed_without_fee(t);
        for ev in &e.0 {
            feed(&mut q, &mut book, ev);
        }
        assert_eq!(q.ahead(), Sz(1 + 4));
    }

    /// From the fee launch, a hypothetical IOC (no fee) runs after the
    /// block's historical takers, which may have paid to go first.
    #[test]
    fn after_fee_launch_our_ioc_follows_the_real_takers() {
        let filled = |t0: u64| {
            let mut e = Ev(Vec::new());
            e.add(t0 + 10, 1, ASK, 100, 5);
            e.fill(t0 + 20, 1, ASK, 100, 5, 2);
            let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
            step(&mut s);
            let ioc = s.submit(BID, Px(100), Sz(5), Tif::Ioc);
            step(&mut s);
            s.order(ioc).filled
        };
        assert_eq!(filled(0), Sz(5), "before: ahead of the real taker");
        assert_eq!(filled(PRIORITY_FEES_LIVE_NS), Sz(2), "after: behind it");
    }

    /// Three real takers hit one ask of 9 for 2 each, having paid 50,
    /// nothing known (an unknown rate) and 5. Ours runs right after the
    /// last one that paid at least as much.
    #[test]
    fn a_paying_ioc_runs_behind_the_takers_that_paid_as_much() {
        let t0 = PRIORITY_FEES_LIVE_NS;
        let run = |ours: u64, rates: [Option<u64>; 3], want: u64| {
            let mut e = Ev(Vec::new());
            e.add(t0 + 10, 1, ASK, 100, 9);
            for (before, after) in [(9, 7), (7, 5), (5, 3)] {
                e.fill(t0 + 20, 1, ASK, 100, before, after);
            }
            let ts_ns = t0 + 20;
            let takers: Vec<_> = (1..)
                .zip(rates)
                .map(|(last_seq, rate)| RankedTaker {
                    ts_ns,
                    last_seq,
                    rate,
                })
                .collect();
            let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers)
                .with_paid_takers([ts_ns])
                .with_taker_priority(ours, takers);
            step(&mut s);
            let ioc = s.submit(BID, Px(100), Sz(9), Tif::Ioc);
            step(&mut s);
            assert_eq!(s.order(ioc).filled, Sz(want), "{ours} against {rates:?}");
            assert_eq!(
                s.taker_priority_fees().unwrap(),
                u128::from(100 * want * ours)
            );
        };
        let r = [Some(50), Some(20), Some(5)];
        run(51, r, 9); // ahead of all
        run(50, r, 7); // an equal rate was there first
        run(21, r, 7);
        run(20, r, 5);
        run(5, r, 3);
        run(0, r, 3); // pays nothing: after a block's takers when one paid
        run(1_000, [Some(50), None, Some(5)], 5); // behind the unknown one
    }

    #[test]
    fn interrupted_ranked_ioc_remains_open_until_withdrawal() {
        let t = PRIORITY_FEES_LIVE_NS;
        for oid in [1, 2] {
            let mut e = Ev(Vec::new());
            e.add(t, 1, ASK, 100, 5);
            e.add(t + 1, oid, ASK, 100, 5);
            e.0[1].class = Class::Taker;
            let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers)
                .with_paid_takers([t + 1])
                .with_taker_priority(1, []);
            step(&mut s);
            let id = s.submit(BID, Px(100), Sz(1), Tif::Ioc);
            let result = s.step().unwrap();
            if oid == 1 {
                // A duplicate oid interrupts the batch before the IOC runs.
                assert!(result.is_err());
                assert_eq!(s.order(id).status, Status::Pending);
                assert_eq!(s.open_orders().collect::<Vec<_>>(), [id]);
                s.withdraw_all();
                assert_eq!(s.order(id).status, Status::Canceled);
            } else {
                result.unwrap();
                assert_eq!(s.order(id).status, Status::Filled);
            }
            assert_eq!(s.open_orders().count(), 0);
        }
    }

    #[test]
    fn ranked_taker_in_next_window_keeps_unpaid_ioc_last() {
        let ts_ns = PRIORITY_FEES_LIVE_NS + 20;
        let mut e = Ev(Vec::new());
        e.add(ts_ns - 10, 1, ASK, 100, 5);
        e.fill(ts_ns, 1, ASK, 100, 5, 3);
        let r = Replay::new(Book::default(), &e.0[..1], ReplayConfig::default());
        let cfg = SimConfig {
            impact: true,
            ..SimConfig::default()
        };
        let mut s = Simulator::unverified(r, cfg)
            .with_paid_takers([])
            .with_taker_priority(10, []);
        step(&mut s);
        let paid = s.submit(BID, Px(100), Sz(3), Tif::Ioc);
        s.set_taker_rate(0);
        let unpaid = s.submit(BID, Px(100), Sz(3), Tif::Ioc);
        let mut carry = s.suspend().unwrap();
        carry.add_ranked_takers([RankedTaker {
            ts_ns,
            last_seq: e.0[1].seq,
            rate: Some(20),
        }]);
        let mut s = Simulator::resume(carry, &e.0[1..]);
        step(&mut s);
        assert_eq!(s.order(paid).filled, Sz(3));
        assert_eq!(s.order(unpaid).filled, Sz(0));
    }

    /// Of two hypothetical IOCs, the one that pays more takes first.
    #[test]
    fn hypothetical_iocs_run_by_rate() {
        let t0 = PRIORITY_FEES_LIVE_NS;
        let mut e = Ev(Vec::new());
        e.add(t0 + 10, 1, ASK, 100, 5);
        e.add(t0 + 20, 2, BID, 50, 1);
        let r = Replay::new(Book::default(), &e.0, ReplayConfig::default());
        let cfg = SimConfig {
            impact: true,
            ..SimConfig::default()
        };
        let mut s = Simulator::unverified(r, cfg).with_taker_priority(1, []);
        step(&mut s);
        let low = s.submit(BID, Px(100), Sz(5), Tif::Ioc);
        s.set_taker_rate(2);
        let high = s.submit(BID, Px(100), Sz(4), Tif::Ioc);
        step(&mut s);
        assert_eq!(s.order(high).filled, Sz(4));
        assert_eq!(s.order(low).filled, Sz(1));
        assert_eq!(s.taker_priority_fees().unwrap(), 100 * (4 * 2 + 1));
    }

    /// 1 bp is 45 ms: at 20 ms a block, two whole blocks sooner. GTC orders
    /// can't pay, 8 bps is the most time that can be bought, and nothing
    /// arrives in a block already run.
    #[test]
    fn a_rate_brings_an_ioc_forward_in_whole_blocks() {
        let mut e = Ev(Vec::new());
        for i in 0..60u64 {
            e.add(i * 20_000_000, i + 1, BID, 50, 1);
        }
        let due = |rate: u64, latency: u64, tif: Tif| {
            let mut s =
                sim(&e.0, latency, CancelTiming::BeforeTakers).with_taker_priority(rate, []);
            for _ in 0..10 {
                step(&mut s);
            }
            let id = s.submit(ASK, Px(50), Sz(1), tif);
            while s.order(id).filled == Sz(0) {
                step(&mut s);
            }
            s.fills()[0].block
        };
        let base = due(0, 30, Tif::Ioc);
        assert_eq!(due(4_444, 30, Tif::Ioc), base, "20 ms less a little: none");
        assert_eq!(due(4_445, 30, Tif::Ioc), base - 1);
        assert_eq!(due(10_000, 30, Tif::Ioc), base - 2);
        assert_eq!(due(80_000, 30, Tif::Ioc), base - 18);
        assert_eq!(due(100_000_000, 30, Tif::Ioc), base - 18);
        assert_eq!(due(10_000, 30, Tif::Gtc), base);
        assert_eq!(due(80_000, 5, Tif::Ioc), due(0, 1, Tif::Ioc), "next block");
    }

    #[test]
    fn takers_walk_the_book_and_cancels_can_miss() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, ASK, 100, 2);
        e.add(10, 2, ASK, 101, 2);
        e.add(10, 3, ASK, 105, 2);
        e.add(20, 4, BID, 50, 1);
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
        step(&mut s);
        let ioc = s.submit(BID, Px(101), Sz(5), Tif::Ioc);
        let gtc = s.submit(BID, Px(100), Sz(3), Tif::Gtc);
        s.cancel(gtc); // same block: the cancel sorts before the GTC
        step(&mut s);
        let o = s.order(ioc);
        assert_eq!((o.status, o.filled), (Status::Expired, Sz(4)));
        let o = s.order(gtc);
        assert_eq!((o.status, o.filled), (Status::Resting, Sz(2)));
        assert!(o.cancel_missed);
        let taker: Vec<_> = s.fills().iter().map(|f| (f.id, f.px.0, f.sz.0)).collect();
        assert_eq!(taker, [(ioc, 100, 2), (ioc, 101, 2), (gtc, 100, 2)]);
        assert_eq!(s.queue_position(gtc).unwrap().remaining, Sz(1));
    }

    /// An ask that takes walks the bids from the best one down to its limit
    /// price, and each level takes its size off what the order has left.
    fn impact_sim(ev: &[Event]) -> Simulator<'_> {
        let r = Replay::new(Book::default(), ev, ReplayConfig::default());
        let cfg = SimConfig {
            impact: true,
            ..SimConfig::default()
        };
        Simulator::unverified(r, cfg)
    }

    #[test]
    fn impact_mode_reports_a_bad_before_instead_of_underflowing() {
        for kind in [
            EventKind::Fill {
                before: Sz(2),
                after: Sz(1),
            },
            EventKind::Resize {
                before: Sz(2),
                after: Sz(1),
            },
        ] {
            let mut e = Ev(Vec::new());
            e.add(10, 1, ASK, 100, 5);
            e.add(20, 2, BID, 90, 1);
            e.push(30, 1, ASK, 100, kind, Class::Taker);
            let mut s = impact_sim(&e.0);
            step(&mut s);
            let ioc = s.submit(BID, Px(100), Sz(4), Tif::Ioc);
            step(&mut s);
            assert_eq!(s.order(ioc).filled, Sz(4));
            assert_eq!(
                s.step(),
                Some(Err(ReplayError::Book {
                    seq: 2,
                    err: BookError::BadFill {
                        oid: 1,
                        tracked: Sz(5),
                        before: Sz(2),
                        after: Sz(1),
                    },
                }))
            );
            assert!(s.step().is_none());
            assert!(s.suspend().is_none());
        }
    }

    #[test]
    fn impact_sweep_depletes_every_queue_at_each_taken_level() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, ASK, 100, 2);
        e.add(10, 2, ASK, 100, 3);
        e.add(10, 3, ASK, 101, 4);
        e.add(10, 4, ASK, 102, 5);
        let mut s = impact_sim(&e.0);
        let makers = [100, 101, 102, 101].map(|px| s.submit(ASK, Px(px), Sz(1), Tif::Alo));
        let buyer = s.submit(BID, Px(102), Sz(6), Tif::Ioc);
        step(&mut s);
        assert_eq!(s.order(buyer).filled, Sz(6));
        assert_eq!(
            makers.map(|id| s.queue_position(id).unwrap().ahead),
            [Sz(0), Sz(3), Sz(5), Sz(3)]
        );
    }

    #[test]
    fn in_impact_mode_a_taker_takes_what_it_hits() {
        // As takers_walk_the_book_and_cancels_can_miss, with impact: the
        // GTC finds the 100 level already taken by the IOC.
        let mut e = Ev(Vec::new());
        e.add(10, 1, ASK, 100, 2);
        e.add(10, 2, ASK, 101, 2);
        e.add(10, 3, ASK, 105, 2);
        e.add(20, 4, BID, 50, 1);
        e.add(30, 5, BID, 50, 1);
        let mut s = impact_sim(&e.0);
        step(&mut s);
        let ioc = s.submit(BID, Px(101), Sz(5), Tif::Ioc);
        let gtc = s.submit(BID, Px(100), Sz(3), Tif::Gtc);
        step(&mut s);
        assert_eq!(s.order(ioc).filled, Sz(4));
        let o = s.order(gtc);
        assert_eq!((o.status, o.filled), (Status::Resting, Sz(0)));
        // A post-only bid at 101 crosses nothing now: 100 and 101 are gone.
        let alo = s.submit(BID, Px(101), Sz(1), Tif::Alo);
        step(&mut s);
        assert_eq!(s.order(alo).status, Status::Resting);
        // The historical book is unchanged.
        assert_eq!(s.book().best_ask(), Some(Px(100)));
    }

    #[test]
    fn crossing_remainder_cannot_trade_twice_in_impact_mode() {
        for impact in [false, true] {
            let mut e = Ev(Vec::new());
            e.add(1, 1, BID, 90, 1);
            e.rests(2, 2, ASK, 100, 5);
            e.add(3, 3, BID, 89, 1);
            e.gone(4, 2, ASK, 100, RemoveReason::Cancel);
            let r = Replay::new(Book::default(), &e.0, ReplayConfig::default());
            let mut s = Simulator::unverified(
                r,
                SimConfig {
                    impact,
                    ..SimConfig::default()
                },
            );
            step(&mut s);
            let maker = s.submit(BID, Px(100), Sz(3), Tif::Alo);
            step(&mut s);
            assert_eq!(s.order(maker).filled, Sz(3));
            let ask = s.submit(ASK, Px(100), Sz(1), Tif::Alo);
            let buyer = s.submit(BID, Px(100), Sz(1), Tif::Ioc);
            step(&mut s);
            assert_eq!(s.order(buyer).filled, Sz(1));
            assert_eq!(
                s.queue_position(ask).unwrap().ahead,
                Sz(if impact { 1 } else { 5 })
            );
            step(&mut s);
            assert_eq!(s.queue_position(ask).unwrap().ahead, Sz(0));
        }
    }

    #[test]
    fn in_impact_mode_history_trades_only_what_is_left() {
        // Our post-only ask rests at 99 in front of the book. Our IOC buy
        // takes 4 of the 5 at 101. A historical buyer then takes all 5:
        // through our price, but only 1 was left to take.
        let run = |impact: bool| {
            let mut e = Ev(Vec::new());
            e.add(10, 1, ASK, 101, 5);
            e.add(10, 2, BID, 90, 1);
            e.add(20, 3, BID, 90, 1);
            e.gone(30, 1, ASK, 101, RemoveReason::Fill);
            let r = Replay::new(Book::default(), &e.0, ReplayConfig::default());
            let mut s = Simulator::unverified(
                r,
                SimConfig {
                    impact,
                    ..SimConfig::default()
                },
            );
            step(&mut s);
            let ask = s.submit(ASK, Px(99), Sz(10), Tif::Alo);
            let ioc = s.submit(BID, Px(101), Sz(4), Tif::Ioc);
            step(&mut s);
            assert_eq!(s.order(ioc).filled, Sz(4));
            step(&mut s);
            s.order(ask).filled
        };
        assert_eq!(run(false), Sz(5));
        assert_eq!(run(true), Sz(1));
    }

    #[test]
    #[allow(clippy::many_single_char_names)]
    fn one_lot_fills_one_order() {
        // Two of our bids at 100, the earlier one first; a historical sell
        // of 3 through 100 fills them in turn, with impact or without, and
        // both when each order reads the flow on its own.
        let run = |flow: Flow, impact: bool| {
            let mut e = Ev(Vec::new());
            e.add(10, 1, BID, 99, 5);
            e.add(10, 2, ASK, 110, 1);
            e.add(20, 3, ASK, 110, 1);
            e.fill(30, 1, BID, 99, 5, 2);
            let r = Replay::new(Book::default(), &e.0, ReplayConfig::default());
            let mut s = Simulator::unverified(
                r,
                SimConfig {
                    flow,
                    impact,
                    ..SimConfig::default()
                },
            );
            step(&mut s);
            let a = s.submit(BID, Px(100), Sz(2), Tif::Alo);
            let b = s.submit(BID, Px(100), Sz(2), Tif::Alo);
            step(&mut s);
            step(&mut s);
            (s.order(a).filled.0, s.order(b).filled.0)
        };
        assert_eq!(run(Flow::PerOrder, false), (2, 2));
        assert_eq!(run(Flow::Shared, false), (2, 1));
        assert_eq!(run(Flow::Shared, true), (2, 1));
        assert_eq!(run(Flow::PerOrder, true), (2, 1), "impact always shares");
    }

    #[test]
    fn a_minimum_signed_bid_keeps_last_price_priority() {
        // The unrestricted Rust API accepts every signed tick. One
        // historical lot crosses both bids, so only the higher one fills.
        let mut e = Ev(Vec::new());
        e.add(10, 1, ASK, 100, 1);
        e.rests(20, 2, ASK, i64::MIN, 1);
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
        let low = s.submit(BID, Px(i64::MIN), Sz(1), Tif::Alo);
        let high = s.submit(BID, Px(i64::MIN + 1), Sz(1), Tif::Alo);
        step(&mut s);
        assert_eq!(s.order(low).status, Status::Resting);
        assert_eq!(s.order(high).status, Status::Resting);
        step(&mut s);
        assert_eq!(s.order(high).filled, Sz(1));
        assert_eq!(s.order(low).filled, Sz(0));
    }

    #[test]
    fn an_ask_taker_walks_the_bids_down_to_its_limit() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 100, 2);
        e.add(10, 2, BID, 99, 3);
        e.add(10, 3, BID, 95, 2);
        e.add(20, 4, ASK, 200, 1);
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
        step(&mut s);
        let ioc = s.submit(ASK, Px(99), Sz(7), Tif::Ioc);
        let gtc = s.submit(ASK, Px(99), Sz(7), Tif::Gtc);
        step(&mut s);
        let o = s.order(ioc);
        assert_eq!((o.status, o.filled), (Status::Expired, Sz(5)));
        let o = s.order(gtc);
        assert_eq!((o.status, o.filled), (Status::Resting, Sz(5)));
        let taker: Vec<_> = s
            .fills()
            .iter()
            .map(|f| (f.id, f.px.0, f.sz.0, f.liquidity))
            .collect();
        let t = Liquidity::Taker;
        assert_eq!(
            taker,
            [
                (ioc, 100, 2, t),
                (ioc, 99, 3, t),
                (gtc, 100, 2, t),
                (gtc, 99, 3, t)
            ]
        );
        // The bid at 95 is below the limit: the rest of the GTC order waits
        // at 99 with nothing ahead of it.
        let pos = s.queue_position(gtc).unwrap();
        assert_eq!((pos.ahead, pos.remaining), (Sz(0), Sz(2)));
    }

    /// A modify and a cancel plus a new order, submitted after the same
    /// block, leave the new order at the same queue place: the back of its
    /// level, behind the post-only orders of its block. A modify keeps no
    /// priority, even at the same price. Returns the queue ahead of the
    /// new order after each block from the one it lands in, and the
    /// statuses of the old and the new order.
    fn requote(modify: bool, px: i64) -> (Vec<u64>, Status, Status) {
        let mut e = Ev(Vec::new());
        e.add(10, 1, BID, 100, 2); // block 0: A
        e.add(20, 2, BID, 100, 4); // block 1: B, ahead of our first order
        e.add(30, 3, BID, 100, 5); // block 2: C, ahead of the new order
        e.add(40, 4, BID, 100, 1); // block 3: D, behind it
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
        step(&mut s);
        let old = s.submit(BID, Px(100), Sz(3), Tif::Alo);
        step(&mut s);
        assert_eq!(s.queue_position(old).unwrap().ahead, Sz(6));
        let new = if modify {
            s.modify(old, Px(px), Sz(3))
        } else {
            s.cancel(old);
            s.submit(BID, Px(px), Sz(3), Tif::Alo)
        };
        let mut ahead = Vec::new();
        while let Some(b) = s.step() {
            b.unwrap();
            ahead.push(s.queue_position(new).unwrap().ahead.0);
        }
        assert_eq!(s.order(new).replaces, modify.then_some(old));
        (ahead, s.order(old).status, s.order(new).status)
    }

    #[test]
    fn a_modify_queues_like_a_cancel_and_a_new_order() {
        let (r, c) = (Status::Resting, Status::Canceled);
        for px in [100, 99] {
            assert_eq!(requote(true, px), requote(false, px), "price {px}");
        }
        assert_eq!(requote(true, 100), (vec![11, 11], c, r));
        assert_eq!(requote(true, 99), (vec![0, 0], c, r));
    }

    /// A modify of an order that is no longer resting changes nothing: the
    /// replacement is never placed. Hyperliquid's default modify places a
    /// post-only order: a GTC replacement is overridden to ALO, and one
    /// that would execute is rejected after the original is canceled
    /// (exchange endpoint doc, "Modify an order", `always_place`).
    #[test]
    fn a_modify_needs_a_resting_order_and_places_a_post_only_order() {
        let mut e = Ev(Vec::new());
        e.add(10, 1, ASK, 101, 2); // block 0
        e.add(20, 2, ASK, 105, 1); // block 1
        e.add(30, 3, ASK, 105, 1); // block 2
        e.add(40, 4, ASK, 106, 1); // block 3
        let mut s = sim(&e.0, 1, CancelTiming::BeforeTakers);
        step(&mut s);
        let ioc = s.submit(BID, Px(100), Sz(1), Tif::Ioc); // expires in block 1
        let gtc = s.submit(BID, Px(100), Sz(3), Tif::Gtc); // rests in block 1
        let gtc2 = s.submit(BID, Px(99), Sz(3), Tif::Gtc); // rests in block 1
        step(&mut s);
        let late = s.modify(ioc, Px(101), Sz(1));
        let up = s.modify(gtc, Px(101), Sz(3)); // would take the ask at 101
        let down = s.modify(gtc2, Px(98), Sz(3)); // would not execute
        // Open: the resting GTC orders, then the pending replacements.
        assert_eq!(
            s.open_orders().collect::<Vec<_>>(),
            [gtc, gtc2, late, up, down]
        );
        step(&mut s);
        assert_eq!(s.open_orders().collect::<Vec<_>>(), [down]);
        assert_eq!(s.order(ioc).status, Status::Expired);
        assert!(s.order(ioc).cancel_missed);
        assert_eq!(s.order(late).status, Status::NotModified);
        assert_eq!(s.order(gtc).status, Status::Canceled);
        assert_eq!(
            (s.order(up).tif, s.order(up).status, s.order(up).filled),
            (Tif::Alo, Status::Rejected, Sz(0))
        );
        assert_eq!(s.order(gtc2).status, Status::Canceled);
        assert_eq!(
            (s.order(down).tif, s.order(down).status),
            (Tif::Alo, Status::Resting)
        );
        assert!(s.fills().is_empty(), "a modify never takes liquidity");
    }

    /// Two of our bids at one price. The second pays for priority, so it
    /// goes ahead of the first while that is young and paid less, and takes
    /// the flow first; otherwise time decides.
    #[test]
    fn a_paying_order_goes_ahead_of_our_own_cheaper_one() {
        const T: u64 = PRIORITY_FEES_LIVE_NS;
        // Rates of our two orders, the ms between them, and whether a real
        // order that paid more than either rests between them.
        let run = |rates: [u64; 2], gap_ms: u64, blocker: bool, impact: bool| {
            let mut e = Ev(Vec::new());
            e.add(T, 1, BID, 99, 9);
            e.add(T, 2, ASK, 110, 1);
            let t1 = T + 1_000_000_000;
            e.add(t1, 3, ASK, 110, 1); // our first order rests
            if blocker {
                e.add(t1 + 1_000_000, 4, BID, 100, 5);
            } else {
                e.add(t1 + 1_000_000, 4, ASK, 111, 5);
            }
            let t2 = t1 + gap_ms * 1_000_000;
            e.add(t2, 5, ASK, 110, 1); // our second one rests
            if blocker {
                e.gone(t2 + 1, 4, BID, 100, RemoveReason::Cancel);
            }
            e.fill(t2 + 2, 1, BID, 99, 9, 6); // 3 lots print through us
            let cfg = SimConfig {
                impact,
                ..SimConfig::default()
            };
            let r = Replay::new(Book::default(), &e.0, ReplayConfig::default());
            let mut s = Simulator::unverified(r, cfg)
                .with_alo_priority(0, FxHashMap::from_iter([(4, 900)]));
            step(&mut s);
            s.set_alo_rate(rates[0]);
            let first = s.submit(BID, Px(100), Sz(2), Tif::Alo);
            step(&mut s);
            step(&mut s);
            s.set_alo_rate(rates[1]);
            let second = s.submit(BID, Px(100), Sz(2), Tif::Alo);
            while let Some(x) = s.step() {
                x.unwrap();
            }
            (s.order(first).filled.0, s.order(second).filled.0)
        };
        for impact in [false, true] {
            assert_eq!(run([0, 0], 100, false, impact), (2, 1), "time");
            assert_eq!(run([0, 5], 100, false, impact), (1, 2), "paid more");
            assert_eq!(run([5, 5], 100, false, impact), (2, 1), "paid the same");
            assert_eq!(run([5, 9], 100, false, impact), (1, 2), "outbid a payer");
            assert_eq!(run([0, 5], 500, false, impact), (2, 1), "window over");
        }
        // Order 4 paid 900: it goes ahead of our first one, so it is not
        // between the two. Had it paid nothing it would be outbid as well.
        assert_eq!(run([0, 5], 100, true, false), (1, 2));
        // Our first one paid 1000, order 4 is behind it, and so are we.
        assert_eq!(run([1_000, 1_001], 100, true, false), (1, 2));
        assert_eq!(run([1_000, 901], 100, true, false), (2, 1));
    }

    /// A splitmix64 stream for the seeded tests below.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (z ^ (z >> 31)) % n
        }
        fn side(&mut self) -> Side {
            if self.below(2) == 0 { BID } else { ASK }
        }
        fn px(&mut self) -> i64 {
            95 + i64::try_from(self.below(11)).unwrap()
        }
    }

    /// Random valid events at eleven prices, both sides overlapping, so
    /// that every way an event can reach a queue is common.
    fn busy_tape(rng: &mut Rng, blocks: u64) -> Vec<Event> {
        let mut ev = Ev(Vec::new());
        let mut live: Vec<(u64, Side, i64, u64)> = Vec::new();
        let mut oid = 0;
        for b in 1..=blocks {
            let ts = PRIORITY_FEES_LIVE_NS + b * 100_000_000;
            for _ in 0..rng.below(12) {
                if live.len() < 5 || rng.below(5) < 2 {
                    oid += 1;
                    let (side, px, sz) = (rng.side(), rng.px(), 1 + rng.below(30));
                    let same: Vec<u64> = live
                        .iter()
                        .filter(|o| (o.1, o.2) == (side, px))
                        .map(|o| o.0)
                        .collect();
                    let insert_before = (!same.is_empty() && rng.below(3) == 0)
                        .then(|| same[usize::try_from(rng.below(same.len() as u64)).unwrap()]);
                    let class = if insert_before.is_none() && rng.below(3) == 0 {
                        Class::Taker
                    } else {
                        Class::Maker
                    };
                    let kind = EventKind::Add {
                        sz: Sz(sz),
                        insert_before,
                    };
                    ev.push(ts, oid, side, px, kind, class);
                    live.push((oid, side, px, sz));
                    continue;
                }
                let i = usize::try_from(rng.below(live.len() as u64)).unwrap();
                let (o, side, px, sz) = live[i];
                match rng.below(6) {
                    0..=2 if sz > 1 => {
                        let after = 1 + rng.below(sz - 1);
                        ev.fill(ts, o, side, px, sz, after);
                        live[i].3 = after;
                    }
                    0..=3 => {
                        ev.gone(ts, o, side, px, RemoveReason::Fill);
                        live.swap_remove(i);
                    }
                    4 => {
                        ev.gone(ts, o, side, px, RemoveReason::Cancel);
                        live.swap_remove(i);
                    }
                    _ => {
                        ev.gone(ts, o, side, px, RemoveReason::SystemCancel(0));
                        live.swap_remove(i);
                    }
                }
            }
        }
        ev.0
    }

    /// The simulator as it was before the price index: every event is
    /// offered to every resting order, and every queue ends every block.
    struct OfferAll(State);

    impl Observer for OfferAll {
        fn on_phase(&mut self, book: &Book, b: &Batch, phase: Class) {
            self.0.on_phase(book, b, phase);
        }
        fn on_event(&mut self, book: &Book, e: &Event) {
            let st = &mut self.0;
            if st.cfg.impact || st.cfg.flow == Flow::Shared {
                let (traded, left) = if st.cfg.impact {
                    st.effective_sizes(book, e)
                } else {
                    event_sizes(book, e)
                };
                let mut pool = lots_offered(e, traded);
                let mut order = st.resting.clone();
                order.sort_unstable_by_key(|id| {
                    let o = &st.orders[id.0 as usize];
                    let px = i128::from(o.px.0);
                    let px = if o.side == BID { -px } else { px };
                    (o.side == ASK, px, st.rested_at[id.0 as usize])
                });
                for id in order {
                    let q = st.queues[id.0 as usize].as_mut().unwrap();
                    let filled = q.on_flow(e, traded, left, Some(&mut pool));
                    if filled > 0 {
                        let slot = st.resting.iter().position(|&r| r == id).unwrap();
                        st.record_fill(slot, filled, e);
                    }
                }
                // In the full scan, remove maker executions from the
                // incoming remainder across every surviving queue.
                if let (true, EventKind::Add { sz, .. }) = (st.cfg.impact, e.kind) {
                    if pool < sz.0 {
                        st.taken.insert(e.oid, sz.0 - pool);
                        for id in &st.resting {
                            let q = st.queues[id.0 as usize].as_mut().unwrap();
                            q.deplete(e.oid, sz.0 - pool);
                        }
                    }
                }
                return;
            }
            let mut slot = 0;
            while slot < st.resting.len() {
                let id = st.resting[slot];
                let filled = st.queues[id.0 as usize].as_mut().unwrap().on_event(book, e);
                if filled == 0 || !st.record_fill(slot, filled, e) {
                    slot += 1;
                }
            }
        }
        fn on_batch_end(&mut self, book: &Book, b: &Batch) {
            self.0.on_batch_end(book, b);
        }
        fn on_block_end(&mut self, _: &Book, _: &Block) {
            for q in self.0.queues.iter_mut().flatten() {
                q.end_block();
            }
        }
    }

    /// Random orders of every kind on a random tape. Returns everything a
    /// caller can read, block by block.
    fn trade_at_random(seed: u64, offer_all: bool) -> (String, usize, u64) {
        use std::fmt::Write as _;
        let mut rng = Rng(seed);
        let ev = busy_tape(&mut rng, 150);
        let cfg = SimConfig {
            latency: NonZeroU64::new(1 + rng.below(2)).unwrap(),
            cancel_timing: if rng.below(2) == 0 {
                CancelTiming::BeforeTakers
            } else {
                CancelTiming::AfterTakers
            },
            flow: if seed.is_multiple_of(3) {
                Flow::PerOrder
            } else {
                Flow::Shared
            },
            impact: seed % 3 == 1,
        };
        let replay = Replay::new(Book::default(), &ev, ReplayConfig::default());
        let mut s = Simulator::unverified(replay, cfg);
        if rng.below(2) == 0 {
            s = s.assume_window_adds_paid();
        }
        let mut log = String::new();
        loop {
            let open: Vec<_> = s.open_orders().collect();
            write!(log, "{open:?}").unwrap();
            for &id in &open {
                write!(log, "{:?}", s.queue_position(id)).unwrap();
                match rng.below(20) {
                    0 => s.cancel(id),
                    1 => {
                        s.modify(id, Px(rng.px()), Sz(1 + rng.below(40)));
                    }
                    _ => {}
                }
            }
            for _ in 0..rng.below(3) {
                let tif = [Tif::Alo, Tif::Gtc, Tif::Gtc, Tif::Ioc];
                let tif = tif[usize::try_from(rng.below(4)).unwrap()];
                s.submit(rng.side(), Px(rng.px()), Sz(rng.below(40)), tif);
            }
            let stepped = if offer_all {
                let mut all = OfferAll(std::mem::take(&mut s.st));
                let stepped = s.replay.step_observed(&mut all);
                s.st = all.0;
                stepped
            } else {
                s.step()
            };
            match stepped {
                None => break,
                Some(b) => b.unwrap(),
            };
        }
        write!(log, "{:?}{:?}{}", s.orders(), s.fills(), s.anomalies()).unwrap();
        (log, s.fills().len(), s.anomalies())
    }

    #[test]
    fn price_index_changes_no_result() {
        let (mut fills, mut anomalies) = ([0; 3], [0; 3]);
        for seed in 0..300 {
            let got = trade_at_random(seed, false);
            assert!(got == trade_at_random(seed, true), "seed {seed}");
            let mode = usize::try_from(seed % 3).unwrap();
            fills[mode] += got.1;
            anomalies[mode] += got.2;
        }
        // The comparison is worth something only if much happened, in
        // every mode.
        assert!(fills.iter().all(|&n| n > 2_000), "{fills:?}");
        assert!(anomalies.iter().all(|&n| n > 25), "{anomalies:?}");
    }

    #[test]
    fn orders_that_end_leave_the_index() {
        let mut ev = Ev(Vec::new());
        ev.add(10, 1, BID, 100, 5);
        ev.add(20, 2, BID, 90, 5);
        ev.fill(30, 1, BID, 100, 5, 1);
        ev.add(40, 3, BID, 89, 5);
        let mut s = sim(&ev.0, 1, CancelTiming::BeforeTakers);
        let filled = s.submit(BID, Px(101), Sz(2), Tif::Alo);
        let canceled = s.submit(BID, Px(99), Sz(2), Tif::Alo);
        s.step().unwrap().unwrap();
        assert_eq!(s.st.resting.len(), 2);
        s.cancel(canceled);
        while let Some(b) = s.step() {
            b.unwrap();
        }
        assert_eq!(s.order(filled).status, Status::Filled);
        assert_eq!(s.order(canceled).status, Status::Canceled);
        assert!(s.st.resting.is_empty() && s.st.by_price.is_empty());
    }
}
