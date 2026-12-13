//! Hypothetical orders on top of a historical replay (DESIGN.md section 7,
//! ROADMAP.md M3).
//!
//! The historical book is never changed by hypothetical orders (no market
//! impact). A hypothetical order is tracked by a [`Queue`]: the historical
//! orders resting ahead of it at its price. It fills when historical fills
//! consume that queue and then reach orders behind it, or when historical
//! fills print through its price. Cancels of orders ahead move it up but
//! never fill it.
//!
//! Latency is counted in blocks, the replay's time unit (DESIGN.md D3): an
//! action submitted after block `t` with latency `k` takes effect in block
//! `t + k`, so it never acts inside the block it reacted to. The data only
//! has the blocks that touch the coin, so `k` of them is at least `k` blocks
//! of the chain.
//!
//! Inside its block the action is placed by Hyperliquid's sort (DESIGN.md
//! S2): ALO orders after the batch's historical ALO adds, then cancels, then
//! GTC and IOC orders ahead of the batch's historical takers. Almost every
//! block is one batch. In a block with several, the action joins the last
//! one, the conservative choice: the data cannot say which batch it would
//! have been in, so it is never placed ahead of an event it could have been
//! behind.

use std::num::NonZeroU64;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::book::{Book, BookError};
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::num::{Px, Sz};
use crate::replay::{Batch, Block, Observer, Replay, ReplayError};

/// How long a trade seen behind a queue may wait for match-time cancels of
/// the orders ahead to explain it (see [`Queue::on_event`]).
pub const OWED_WINDOW_NS: u64 = 2_000_000_000;

/// The historical queue in front of one virtual resting order.
#[derive(Clone, Debug)]
pub struct Queue {
    side: Side,
    px: Px,
    remaining: u64,
    ahead: u64,
    ahead_oids: FxHashSet<u64>,
    owed: u64,
    owed_ts: u64,
    anomalies: u64,
}

impl Queue {
    /// A virtual order of `sz` joining the back of the level at `px` now.
    pub fn join_back(book: &Book, side: Side, px: Px, sz: Sz) -> Self {
        Self::from_orders(side, px, sz, book.level_orders(side, px).into_iter())
    }

    /// A virtual order of `sz` taking the queue position of the resting
    /// historical order `oid` (used to ask "what if this order had stayed").
    /// `None` if `oid` is not resting.
    pub fn in_place_of(book: &Book, oid: u64, sz: Sz) -> Option<(Side, Self)> {
        let (side, px, _) = book.order(oid)?;
        let ahead = book
            .level_orders(side, px)
            .into_iter()
            .take_while(|&(o, _)| o != oid);
        Some((side, Self::from_orders(side, px, sz, ahead)))
    }

    fn from_orders(side: Side, px: Px, sz: Sz, ahead: impl Iterator<Item = (u64, Sz)>) -> Self {
        let mut q = Self {
            side,
            px,
            remaining: sz.0,
            ahead: 0,
            ahead_oids: FxHashSet::default(),
            owed: 0,
            owed_ts: 0,
            anomalies: 0,
        };
        for (oid, s) in ahead {
            q.ahead += s.0;
            q.ahead_oids.insert(oid);
        }
        q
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

    /// Size traded behind this order that waits for match-time cancels of
    /// the orders ahead (see [`Self::on_event`]).
    pub fn owed(&self) -> Sz {
        Sz(self.owed)
    }

    /// Trades seen behind this order while size was still ahead of it and
    /// not explained by match-time cancels in the same `ts`. Zero under
    /// strict FIFO; a nonzero count means the data broke the model.
    pub fn anomalies(&self) -> u64 {
        self.anomalies
    }

    /// Account for one historical event, seen before it is applied to
    /// `book`. Returns the size this order fills because of it.
    ///
    /// A trade on an order behind this one while size is still ahead is
    /// held as owed. Hyperliquid's matching skips resting orders that fail
    /// a check at match time (margin, self-trade, reduce-only) and cancels
    /// them, but the data lists those cancels after the fills, sometimes
    /// stamped with the next block. If such cancels clear the queue ahead
    /// within [`OWED_WINDOW_NS`], the owed size fills this order; otherwise
    /// it counts as an anomaly.
    pub fn on_event(&mut self, book: &Book, e: &Event) -> u64 {
        if self.owed > 0 && e.ts_ns > self.owed_ts.saturating_add(OWED_WINDOW_NS) {
            self.anomalies += 1;
            self.owed = 0;
        }
        if e.side != self.side || self.remaining == 0 {
            return 0;
        }
        // (size traded against the resting order, size it leaves the level with)
        let (traded, left) = match e.kind {
            EventKind::Add { .. } => return 0,
            EventKind::Fill { before, after } => {
                let d = before.0.saturating_sub(after.0);
                (d, d)
            }
            EventKind::Resize { before, after } => (0, before.0.saturating_sub(after.0)),
            EventKind::Remove { reason } => {
                let s = book.size_of(e.oid).map_or(0, |s| s.0);
                (if reason == RemoveReason::Fill { s } else { 0 }, s)
            }
        };
        if e.px == self.px {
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
                if self.owed == 0 {
                    self.owed_ts = e.ts_ns;
                }
                self.owed += traded;
                return 0;
            }
            return self.take(traded);
        }
        let through = match self.side {
            Side::Bid => e.px < self.px,
            Side::Ask => e.px > self.px,
        };
        if through && traded > 0 {
            self.take(traded)
        } else {
            0
        }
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

/// Simulator settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimConfig {
    /// Blocks between submitting an action and its taking effect. At least
    /// 1: an action cannot land in the block it was submitted after.
    pub latency: NonZeroU64,
    /// Where cancels run inside their block.
    pub cancel_timing: CancelTiming,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            latency: NonZeroU64::MIN,
            cancel_timing: CancelTiming::default(),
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
    /// ALO that would have crossed.
    Rejected,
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
    /// Block in which the order reaches the book ([`Block::index`]).
    pub live_block: u64,
    /// Status.
    pub status: Status,
    /// Filled size so far.
    pub filled: Sz,
    /// A cancel arrived when the order was not resting, so it did nothing.
    pub cancel_missed: bool,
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

#[derive(Clone, Copy, Debug)]
enum Action {
    Place(OrderId),
    Cancel(OrderId),
}

#[derive(Debug, Default)]
struct State {
    cfg: SimConfig,
    orders: Vec<SimOrder>,
    queues: Vec<Option<Queue>>,
    resting: Vec<OrderId>,
    pending: Vec<(u64, Action)>,
    fills: Vec<SimFill>,
    block: u64,
}

/// A replay with hypothetical orders.
#[derive(Debug)]
pub struct Simulator<'a> {
    replay: Replay<'a>,
    st: State,
}

impl<'a> Simulator<'a> {
    /// Wrap a replay that has not started yet, or that is between blocks.
    pub fn new(replay: Replay<'a>, cfg: SimConfig) -> Self {
        Self {
            replay,
            st: State {
                cfg,
                ..State::default()
            },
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

    /// Block in which an action submitted now takes effect.
    pub fn effective_block(&self) -> u64 {
        // Submitted after block t = done - 1, effective at t + k.
        self.replay.blocks_done() + self.st.cfg.latency.get() - 1
    }

    /// Submit an order. It reaches the book in [`Self::effective_block`].
    ///
    /// # Panics
    ///
    /// Panics on the 2^32nd order of one simulator.
    pub fn submit(&mut self, side: Side, px: Px, sz: Sz, tif: Tif) -> OrderId {
        let due = self.effective_block();
        let id = OrderId(u32::try_from(self.st.orders.len()).expect("fewer than 2^32 orders"));
        self.st.orders.push(SimOrder {
            side,
            px,
            sz,
            tif,
            live_block: due,
            status: Status::Pending,
            filled: Sz(0),
            cancel_missed: false,
        });
        self.st.queues.push(None);
        self.st.pending.push((due, Action::Place(id)));
        id
    }

    /// Request a cancel. It takes effect in [`Self::effective_block`], at
    /// the point set by [`SimConfig::cancel_timing`].
    pub fn cancel(&mut self, id: OrderId) {
        let due = self.effective_block();
        self.st.pending.push((due, Action::Cancel(id)));
    }

    /// An order's state.
    pub fn order(&self, id: OrderId) -> &SimOrder {
        &self.st.orders[id.0 as usize]
    }

    /// Every fill so far, in time order.
    pub fn fills(&self) -> &[SimFill] {
        &self.st.fills
    }

    /// Queue position of a resting order.
    pub fn queue_position(&self, id: OrderId) -> Option<QueuePosition> {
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

    /// Run the next block with the hypothetical orders.
    pub fn step(&mut self) -> Option<Result<Block, ReplayError>> {
        self.replay.step_observed(&mut self.st)
    }
}

impl State {
    fn due(&self, b: &Batch, pred: impl Fn(&Self, Action) -> bool) -> Vec<Action> {
        self.pending
            .iter()
            .filter(|&&(due, a)| due <= b.block && pred(self, a))
            .map(|&(_, a)| a)
            .collect()
    }

    fn drop_done(&mut self, done: &[Action]) {
        self.pending.retain(|&(_, a)| {
            !done.iter().any(|d| match (d, a) {
                (Action::Place(x), Action::Place(y)) | (Action::Cancel(x), Action::Cancel(y)) => {
                    *x == y
                }
                _ => false,
            })
        });
    }

    fn rest(&mut self, book: &Book, id: OrderId, sz: Sz) {
        let o = &mut self.orders[id.0 as usize];
        o.status = Status::Resting;
        self.queues[id.0 as usize] = Some(Queue::join_back(book, o.side, o.px, sz));
        self.resting.push(id);
    }

    fn place_alo(&mut self, book: &Book, id: OrderId) {
        let o = self.orders[id.0 as usize];
        let crosses = match o.side {
            Side::Bid => book.best_ask().is_some_and(|a| o.px >= a),
            Side::Ask => book.best_bid().is_some_and(|b| o.px <= b),
        };
        if crosses {
            self.orders[id.0 as usize].status = Status::Rejected;
        } else {
            self.rest(book, id, o.sz);
        }
    }

    fn place_taker(&mut self, book: &Book, b: &Batch, id: OrderId) {
        let o = self.orders[id.0 as usize];
        let opp = match o.side {
            Side::Bid => Side::Ask,
            Side::Ask => Side::Bid,
        };
        let mut left = o.sz.0;
        for (px, l) in book.levels_best_first(opp) {
            let crosses = match o.side {
                Side::Bid => px <= o.px,
                Side::Ask => px >= o.px,
            };
            if left == 0 || !crosses {
                break;
            }
            let f = left.min(l.total);
            if f == 0 {
                continue; // a level emptied by fills, not yet removed
            }
            left -= f;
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
            self.rest(book, id, Sz(left));
        } else {
            self.orders[id.0 as usize].status = Status::Expired;
        }
    }

    fn apply_cancel(&mut self, id: OrderId) {
        let o = &mut self.orders[id.0 as usize];
        if o.status == Status::Resting {
            o.status = Status::Canceled;
            self.resting.retain(|&r| r != id);
        } else {
            o.cancel_missed = true;
        }
    }

    fn run_cancels(&mut self, b: &Batch) {
        let cancels = self.due(b, |_, a| matches!(a, Action::Cancel(_)));
        for &a in &cancels {
            if let Action::Cancel(id) = a {
                self.apply_cancel(id);
            }
        }
        self.drop_done(&cancels);
    }
}

impl Observer for State {
    fn on_phase(&mut self, book: &Book, b: &Batch, phase: Class) {
        self.block = b.block;
        // Hypothetical actions join the last batch of their block.
        if self.pending.is_empty() || !b.last {
            return;
        }
        let is = |tif_alo: bool| {
            move |s: &Self, a: Action| match a {
                Action::Place(id) => (s.orders[id.0 as usize].tif == Tif::Alo) == tif_alo,
                Action::Cancel(_) => false,
            }
        };
        match phase {
            Class::Lead | Class::Maker => {}
            Class::Cancel => {
                let alos = self.due(b, is(true));
                for &a in &alos {
                    if let Action::Place(id) = a {
                        self.place_alo(book, id);
                    }
                }
                self.drop_done(&alos);
                if self.cfg.cancel_timing == CancelTiming::BeforeTakers {
                    self.run_cancels(b);
                }
            }
            Class::Taker => {
                let takers = self.due(b, is(false));
                for &a in &takers {
                    if let Action::Place(id) = a {
                        self.place_taker(book, b, id);
                    }
                }
                self.drop_done(&takers);
            }
        }
    }

    fn on_event(&mut self, book: &Book, e: &Event) {
        let mut slot = 0;
        while slot < self.resting.len() {
            let id = self.resting[slot];
            let queue = self.queues[id.0 as usize]
                .as_mut()
                .expect("resting orders have a queue");
            let filled = queue.on_event(book, e);
            if filled == 0 {
                slot += 1;
                continue;
            }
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
            if queue.remaining == 0 {
                order.status = Status::Filled;
                self.resting.swap_remove(slot);
            } else {
                slot += 1;
            }
        }
    }

    fn on_batch_end(&mut self, _book: &Book, b: &Batch) {
        let after_takers = self.cfg.cancel_timing == CancelTiming::AfterTakers;
        if after_takers && b.last && !self.pending.is_empty() {
            self.run_cancels(b);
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

/// Orders resized or removed by a match-time cancel (not plain FIFO
/// orders), and the other orders that traded.
fn twin_candidates(events: &[Event]) -> (FxHashSet<u64>, FxHashSet<u64>) {
    let special: FxHashSet<u64> = events
        .iter()
        .filter(|e| {
            matches!(
                e.kind,
                EventKind::Resize { .. }
                    | EventKind::Remove {
                        reason: RemoveReason::SystemCancel(_)
                    }
            )
        })
        .map(|e| e.oid)
        .collect();
    let traded = events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::Fill { .. }) && !special.contains(&e.oid))
        .map(|e| e.oid)
        .collect();
    (special, traded)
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
    struct Twin {
        q: Queue,
        got: u64,
        want: u64,
        removed: bool,
        filled_out: bool,
    }
    let (special, traded) = twin_candidates(events);
    let twin = |q| Twin {
        q,
        got: 0,
        want: 0,
        removed: false,
        filled_out: false,
    };
    let mut book = start.clone();
    let mut twins: FxHashMap<u64, Twin> = FxHashMap::default();
    for side in [Side::Bid, Side::Ask] {
        for (px, _) in start.levels_best_first(side) {
            for (oid, sz) in start.level_orders(side, px) {
                if traded.contains(&oid) {
                    let (_, q) = Queue::in_place_of(start, oid, sz).expect("resting");
                    twins.insert(oid, twin(q));
                }
            }
        }
    }
    let mut v = Validation {
        orders: traded.len() as u64,
        excluded: special.len() as u64,
        ..Validation::default()
    };
    let check = |twins: &mut FxHashMap<u64, Twin>, v: &mut Validation, seq: u64| {
        v.blocks += 1;
        for (oid, t) in twins.iter() {
            if t.q.owed() > Sz(0) {
                continue; // settles within OWED_WINDOW_NS
            }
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
        twins.retain(|_, t| {
            let done = t.removed && t.q.owed() == Sz(0);
            if done {
                v.anomalies += t.q.anomalies();
            }
            !done
        });
    };
    for (i, e) in events.iter().enumerate() {
        if i > 0 && e.ts_ns != events[i - 1].ts_ns {
            check(&mut twins, &mut v, e.seq);
        }
        for (&oid, t) in &mut twins {
            // A filled twin may still collect size owed to it later in the
            // same block; a canceled one stops at its cancel.
            if !t.removed || t.filled_out {
                t.got += t.q.on_event(&book, e);
            }
            if e.oid == oid {
                if let EventKind::Fill { before, after } = e.kind {
                    t.want += before.0 - after.0;
                    v.trades += 1;
                }
            }
        }
        book.apply(e)?;
        match e.kind {
            EventKind::Add { sz, .. } if traded.contains(&e.oid) => {
                let (_, q) = Queue::in_place_of(&book, e.oid, sz).expect("just added");
                twins.insert(e.oid, twin(q));
            }
            EventKind::Remove { reason } => {
                if let Some(t) = twins.get_mut(&e.oid) {
                    t.removed = true;
                    t.filled_out = reason == RemoveReason::Fill;
                }
            }
            _ => {}
        }
    }
    check(&mut twins, &mut v, u64::MAX);
    v.anomalies += twins.values().map(|t| t.q.anomalies()).sum::<u64>();
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::ReplayConfig;

    const BID: Side = Side::Bid;
    const ASK: Side = Side::Ask;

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
        fn gone(&mut self, ts: u64, oid: u64, side: Side, px: i64, reason: RemoveReason) {
            let class = if reason == RemoveReason::Fill {
                Class::Taker
            } else {
                Class::Cancel
            };
            self.push(ts, oid, side, px, EventKind::Remove { reason }, class);
        }
    }

    fn sim(ev: &[Event], latency: u64, timing: CancelTiming) -> Simulator<'_> {
        let r = Replay::new(Book::default(), ev, ReplayConfig::default());
        Simulator::new(
            r,
            SimConfig {
                latency: NonZeroU64::new(latency).unwrap(),
                cancel_timing: timing,
            },
        )
    }

    fn step(s: &mut Simulator<'_>) -> Block {
        s.step().unwrap().unwrap()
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
    fn cancels_before_takers_avoid_the_sweep() {
        let o = cancel_race(CancelTiming::BeforeTakers);
        assert_eq!((o.status, o.filled), (Status::Canceled, Sz(0)));
        let o = cancel_race(CancelTiming::AfterTakers);
        assert_eq!((o.status, o.filled), (Status::Filled, Sz(3)));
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
}
