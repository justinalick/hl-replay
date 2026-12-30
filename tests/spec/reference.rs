//! A plain reference matcher for the simulator (ROADMAP.md M13).
//!
//! Written from DESIGN.md section 7, not from `src/sim.rs`: no performance
//! work, no shared logic with the engine, one sitting to read. It shares
//! only data types with the library (events, order states, fills), so its
//! answers can be compared field by field.
//!
//! The whole book is one `Vec` in arrival order: historical orders and the
//! resting hypothetical orders side by side. A level's queue is that `Vec`
//! filtered by side and price, so "ahead of" is "earlier in the `Vec`".
//! By default hypothetical orders never change historical flow. Each
//! historical event's flow goes to the resting hypothetical orders in price,
//! then time, priority, each lot to one of them; size owed to an order is
//! set aside from the flow when it is owed. With `Flow::PerOrder` each order
//! is offered the whole flow instead, as if it were the only one.
//!
//! In impact mode (DESIGN.md section 7) every historical order also has a
//! size in the world with the hypothetical orders, its effective size. A
//! hypothetical taker takes from effective sizes, in queue order. A
//! historical fill or cut takes its size off the effective size, as far as
//! it goes; a fill's flow is what it took there. The flow is always shared.
//!
//! A block is run as an explicit list of steps. Its batches are the runs of
//! events whose class never drops. The last batch takes the hypothetical
//! actions that are due, placed by Hyperliquid's sort (DESIGN.md S2):
//!
//! 1. historical lead and post-only events,
//! 2. hypothetical post-only orders (and modifies that place one), at the
//!    back of the post-only phase,
//! 3. hypothetical cancels, under the real rule,
//! 4. historical cancels,
//! 5. hypothetical GTC and IOC orders (and modifies that place one), ahead
//!    of the historical takers,
//! 6. historical takers,
//! 7. hypothetical cancels, under the takers-before-cancels counterfactual.

use hyperghost::sim::{CancelTiming, Flow, Liquidity, OrderId, SimFill, SimOrder, Status, Tif};
use hyperghost::{Class, Event, EventKind, Px, RemoveReason, Side, Sz};

/// A hypothetical action, as submitted.
#[derive(Clone, Copy, Debug)]
pub enum Action {
    Place(OrderId),
    Cancel(OrderId),
    Modify { old: OrderId, new: OrderId },
}

/// One level of the historical book: side, price, (oid, size) in queue order.
pub type Level = (Side, Px, Vec<(u64, u64)>);

#[derive(Clone, Copy, Debug)]
enum Entry {
    /// A historical order: oid, side, price, size.
    Hist(u64, Side, Px, u64),
    /// A resting hypothetical order.
    Virt(OrderId),
}

/// How often each rule fired, so a test can check that the random inputs
/// reach every rule.
#[derive(Clone, Copy, Debug, Default)]
pub struct Coverage {
    pub impact_takes: u64,
    pub shared_flow: u64,
    pub shared_flow_no_impact: u64,
    pub depleted_fills: u64,
    pub split_blocks: u64,
    pub queue_fills: u64,
    pub through_fills: u64,
    pub crossing_taker_fills: u64,
    pub owed_released: u64,
    pub anomalies: u64,
    pub taker_fills: u64,
    pub rejected: u64,
    pub expired: u64,
    pub rested_gtc: u64,
    pub modified: u64,
    pub not_modified: u64,
    pub canceled: u64,
    pub cancel_missed: u64,
}

/// The reference simulator.
#[derive(Debug, Default)]
pub struct Reference {
    pub cov: Coverage,
    /// Blocks until a cancel, a post-only order and a taker land.
    pub latency: [u64; 3],
    pub timing: CancelTiming,
    /// Each lot of flow goes to one order.
    pub share: bool,
    pub impact: bool,
    pub orders: Vec<SimOrder>,
    pub fills: Vec<SimFill>,
    pub anomalies: u64,
    /// Unfilled size of each hypothetical order.
    remaining: Vec<u64>,
    /// Size traded behind each order while size was still ahead of it.
    owed: Vec<u64>,
    book: Vec<Entry>,
    /// Impact mode: effective size of each historical order.
    eff: std::collections::HashMap<u64, u64>,
    pending: Vec<(u64, Action)>,
    blocks_done: u64,
}

fn better_or_equal(side: Side, a: Px, b: Px) -> bool {
    match side {
        Side::Bid => a >= b,
        Side::Ask => a <= b,
    }
}

fn other(side: Side) -> Side {
    match side {
        Side::Bid => Side::Ask,
        Side::Ask => Side::Bid,
    }
}

impl Reference {
    pub fn new(latency: [u64; 3], timing: CancelTiming, flow: Flow, impact: bool) -> Self {
        Self {
            latency,
            timing,
            share: impact || flow == Flow::Shared,
            impact,
            ..Self::default()
        }
    }

    /// Size of a historical order as hypothetical orders see it: its
    /// effective size in impact mode, else its size.
    fn seen(&self, oid: u64, size: u64) -> u64 {
        if self.impact { self.eff[&oid] } else { size }
    }

    // ----- submitting -----

    fn due(&self, kind: usize) -> u64 {
        // Submitted after block blocks_done - 1, lands latency blocks later.
        self.blocks_done + self.latency[kind] - 1
    }

    fn order_due(&self, tif: Tif) -> u64 {
        self.due(if tif == Tif::Alo { 1 } else { 2 })
    }

    fn new_order(
        &mut self,
        side: Side,
        px: Px,
        sz: Sz,
        tif: Tif,
        replaces: Option<OrderId>,
    ) -> OrderId {
        let id = OrderId(u32::try_from(self.orders.len()).unwrap());
        self.orders.push(SimOrder {
            side,
            px,
            sz,
            tif,
            live_block: self.order_due(tif),
            status: Status::Pending,
            filled: Sz(0),
            cancel_missed: false,
            replaces,
        });
        self.remaining.push(sz.0);
        self.owed.push(0);
        id
    }

    pub fn submit(&mut self, side: Side, px: Px, sz: Sz, tif: Tif) -> OrderId {
        let id = self.new_order(side, px, sz, tif, None);
        self.pending.push((self.order_due(tif), Action::Place(id)));
        id
    }

    pub fn modify(&mut self, old: OrderId, px: Px, sz: Sz) -> OrderId {
        let o = self.orders[old.0 as usize];
        // Hyperliquid's default modify places a post-only order (a GTC one
        // is overridden to ALO; one that would execute is rejected).
        let new = self.new_order(o.side, px, sz, Tif::Alo, Some(old));
        self.pending
            .push((self.due(1), Action::Modify { old, new }));
        new
    }

    pub fn cancel(&mut self, id: OrderId) {
        self.pending.push((self.due(0), Action::Cancel(id)));
    }

    // ----- reading -----

    /// Historical orders at one level, in queue order.
    fn level(&self, side: Side, px: Px) -> Vec<(u64, u64)> {
        self.book
            .iter()
            .filter_map(|e| match *e {
                Entry::Hist(oid, s, p, sz) if s == side && p == px => Some((oid, sz)),
                _ => None,
            })
            .collect()
    }

    /// Historical L4 book: (side, price, queue), best levels first.
    pub fn levels(&self) -> Vec<Level> {
        let mut out = Vec::new();
        for side in [Side::Bid, Side::Ask] {
            let mut pxs: Vec<Px> = self
                .book
                .iter()
                .filter_map(|e| match *e {
                    Entry::Hist(_, s, p, _) if s == side => Some(p),
                    _ => None,
                })
                .collect();
            pxs.sort_by_key(|p| match side {
                Side::Bid => -p.0,
                Side::Ask => p.0,
            });
            pxs.dedup();
            for px in pxs {
                out.push((side, px, self.level(side, px)));
            }
        }
        out
    }

    /// Best price with size on `side`: a level of orders filled to zero but
    /// not yet removed has nothing to trade against.
    fn best(&self, side: Side) -> Option<Px> {
        self.levels()
            .into_iter()
            .filter(|(s, _, q)| {
                *s == side && q.iter().map(|&(oid, sz)| self.seen(oid, sz)).sum::<u64>() > 0
            })
            .map(|(_, px, _)| px)
            .next()
    }

    fn hist_position(&self, oid: u64) -> Option<usize> {
        self.book
            .iter()
            .position(|e| matches!(e, Entry::Hist(o, ..) if *o == oid))
    }

    fn position(&self, id: OrderId) -> Option<usize> {
        self.book
            .iter()
            .position(|e| matches!(e, Entry::Virt(v) if *v == id))
    }

    /// Historical size ahead of a resting hypothetical order.
    fn ahead(&self, id: OrderId) -> Option<u64> {
        let at = self.position(id)?;
        let o = self.orders[id.0 as usize];
        Some(
            self.book[..at]
                .iter()
                .map(|e| match *e {
                    Entry::Hist(oid, s, p, sz) if s == o.side && p == o.px => self.seen(oid, sz),
                    _ => 0,
                })
                .sum(),
        )
    }

    /// (size ahead, unfilled size) of a resting order; `None` otherwise.
    pub fn queue_position(&self, id: OrderId) -> Option<(Sz, Sz)> {
        Some((Sz(self.ahead(id)?), Sz(self.remaining[id.0 as usize])))
    }

    fn resting(&self) -> Vec<OrderId> {
        self.book
            .iter()
            .filter_map(|e| match *e {
                Entry::Virt(id) => Some(id),
                Entry::Hist(..) => None,
            })
            .collect()
    }

    // ----- running a block -----

    /// Run one block: `events` all share one block time.
    pub fn run_block(&mut self, events: &[Event]) {
        let index = self.blocks_done;
        let ts = events[0].ts_ns;
        // Batches: maximal runs whose class never drops.
        let mut batches: Vec<&[Event]> = Vec::new();
        let mut start = 0;
        for i in 1..events.len() {
            if events[i].class < events[i - 1].class {
                batches.push(&events[start..i]);
                start = i;
            }
        }
        batches.push(&events[start..]);
        self.cov.split_blocks += u64::from(batches.len() > 1);
        let last = batches.len() - 1;
        for (n, batch) in batches.into_iter().enumerate() {
            let of = |classes: &[Class]| {
                batch
                    .iter()
                    .filter(|e| classes.contains(&e.class))
                    .copied()
                    .collect::<Vec<_>>()
            };
            if n != last {
                for e in batch {
                    self.hist(index, e);
                }
                continue;
            }
            let due: Vec<Action> = self
                .pending
                .iter()
                .filter(|(d, _)| *d <= index)
                .map(|&(_, a)| a)
                .collect();
            self.pending.retain(|(d, _)| *d > index);
            let tif_of = |r: &Self, a: Action| match a {
                Action::Place(id) | Action::Modify { new: id, .. } => {
                    Some(r.orders[id.0 as usize].tif)
                }
                Action::Cancel(_) => None,
            };
            let alos: Vec<Action> = due
                .iter()
                .copied()
                .filter(|&a| tif_of(self, a) == Some(Tif::Alo))
                .collect();
            let takers: Vec<Action> = due
                .iter()
                .copied()
                .filter(|&a| matches!(tif_of(self, a), Some(Tif::Gtc | Tif::Ioc)))
                .collect();
            let cancels: Vec<Action> = due
                .iter()
                .copied()
                .filter(|&a| tif_of(self, a).is_none())
                .collect();

            for e in of(&[Class::Lead, Class::Maker]) {
                self.hist(index, &e);
            }
            for a in alos {
                self.act(index, ts, a);
            }
            if self.timing == CancelTiming::BeforeTakers {
                for &a in &cancels {
                    self.act(index, ts, a);
                }
            }
            for e in of(&[Class::Cancel]) {
                self.hist(index, &e);
            }
            for a in takers {
                self.act(index, ts, a);
            }
            for e in of(&[Class::Taker]) {
                self.hist(index, &e);
            }
            if self.timing == CancelTiming::AfterTakers {
                for &a in &cancels {
                    self.act(index, ts, a);
                }
            }
        }
        // What is still owed when the block ends has no explanation.
        for owed in &mut self.owed {
            if *owed > 0 {
                self.anomalies += 1;
                self.cov.anomalies += 1;
                *owed = 0;
            }
        }
        self.blocks_done += 1;
    }

    fn act(&mut self, block: u64, ts: u64, a: Action) {
        let id = match a {
            Action::Cancel(id) => {
                self.cancel_now(id);
                return;
            }
            Action::Place(id) => id,
            Action::Modify { old, new } => {
                if self.orders[old.0 as usize].status != Status::Resting {
                    self.orders[old.0 as usize].cancel_missed = true;
                    self.orders[new.0 as usize].status = Status::NotModified;
                    self.cov.not_modified += 1;
                    return;
                }
                self.cov.modified += 1;
                self.cancel_now(old);
                new
            }
        };
        let o = self.orders[id.0 as usize];
        if o.tif == Tif::Alo {
            // Post-only: rejected if it would cross, else joins the back.
            let crosses = self
                .best(other(o.side))
                .is_some_and(|b| better_or_equal(o.side, o.px, b));
            if crosses {
                self.orders[id.0 as usize].status = Status::Rejected;
                self.cov.rejected += 1;
            } else {
                self.rest(id);
            }
            return;
        }
        // GTC or IOC: take from the visible opposite levels, best first;
        // in impact mode from each order's effective size, in queue order.
        let mut left = o.sz.0;
        for (side, px, q) in self.levels() {
            if side != other(o.side) || left == 0 || !better_or_equal(o.side, o.px, px) {
                continue;
            }
            let take = if self.impact {
                let mut got = 0;
                for (oid, _) in q {
                    let e = self.eff.get_mut(&oid).unwrap();
                    let f = (left - got).min(*e);
                    *e -= f;
                    got += f;
                    if f > 0 {
                        self.cov.impact_takes += 1;
                    }
                }
                got
            } else {
                left.min(q.iter().map(|x| x.1).sum())
            };
            if take > 0 {
                left -= take;
                self.cov.taker_fills += 1;
                self.fills.push(SimFill {
                    id,
                    block,
                    ts_ns: ts,
                    px,
                    sz: Sz(take),
                    liquidity: Liquidity::Taker,
                });
            }
        }
        self.orders[id.0 as usize].filled = Sz(o.sz.0 - left);
        self.remaining[id.0 as usize] = left;
        if left == 0 {
            self.orders[id.0 as usize].status = Status::Filled;
        } else if o.tif == Tif::Gtc {
            self.cov.rested_gtc += 1;
            self.rest(id);
        } else {
            self.cov.expired += 1;
            self.orders[id.0 as usize].status = Status::Expired;
        }
    }

    fn rest(&mut self, id: OrderId) {
        self.orders[id.0 as usize].status = Status::Resting;
        self.book.push(Entry::Virt(id));
    }

    fn cancel_now(&mut self, id: OrderId) {
        if self.orders[id.0 as usize].status == Status::Resting {
            self.orders[id.0 as usize].status = Status::Canceled;
            self.cov.canceled += 1;
            let at = self.position(id).unwrap();
            self.book.remove(at);
        } else {
            self.orders[id.0 as usize].cancel_missed = true;
            self.cov.cancel_missed += 1;
        }
    }

    fn fill(&mut self, id: OrderId, block: u64, ts: u64, size: u64) -> u64 {
        let f = size.min(self.remaining[id.0 as usize]);
        if f == 0 {
            return 0;
        }
        self.remaining[id.0 as usize] -= f;
        let o = &mut self.orders[id.0 as usize];
        o.filled.0 += f;
        self.fills.push(SimFill {
            id,
            block,
            ts_ns: ts,
            px: o.px,
            sz: Sz(f),
            liquidity: Liquidity::Maker,
        });
        if self.remaining[id.0 as usize] == 0 {
            o.status = Status::Filled;
            self.owed[id.0 as usize] = 0;
            let at = self.position(id).unwrap();
            self.book.remove(at);
        }
        f
    }

    /// One historical event: first what it does to each resting
    /// hypothetical order, then the event itself.
    fn hist(&mut self, block: u64, e: &Event) {
        let size = self.hist_position(e.oid).map_or(0, |i| match self.book[i] {
            Entry::Hist(_, _, _, sz) => sz,
            Entry::Virt(_) => unreachable!(),
        });
        let traded = self.traded(e, size);
        // One pool of flow, handed out in price-time priority.
        let mut pool = match e.kind {
            EventKind::Add { sz, .. } => sz.0,
            _ => traded,
        };
        let mut order = self.resting();
        if self.share {
            order.sort_by_key(|id| {
                let o = self.orders[id.0 as usize];
                let px = if o.side == Side::Bid { -o.px.0 } else { o.px.0 };
                (o.side == Side::Ask, px, self.position(*id).unwrap())
            });
        }
        let mut released = Vec::new();
        for id in order {
            let o = self.orders[id.0 as usize];
            let avail = if self.share { pool } else { u64::MAX };
            if e.side != o.side {
                // A taker that rests at a price crossing ours would have
                // traded with us first. A post-only one would be rejected.
                if let EventKind::Add { sz, .. } = e.kind {
                    if e.class == Class::Taker && better_or_equal(o.side, o.px, e.px) {
                        self.cov.crossing_taker_fills += 1;
                        let held = self.owed[id.0 as usize];
                        let f = self.fill(id, block, e.ts_ns, sz.0.min(avail));
                        self.spend(&mut pool, f, sz.0);
                        self.give_back(id, held, &mut pool);
                    }
                }
                continue;
            }
            if e.px != o.px {
                // A trade through our price on our side.
                if traded > 0 && better_or_equal(o.side, o.px, e.px) {
                    self.cov.through_fills += 1;
                    let held = self.owed[id.0 as usize];
                    let f = self.fill(id, block, e.ts_ns, traded.min(avail));
                    self.spend(&mut pool, f, traded);
                    self.give_back(id, held, &mut pool);
                }
                continue;
            }
            // Positions now: an earlier fill may have taken one of ours off.
            let mine = self.position(id).unwrap();
            let is_ahead = self.hist_position(e.oid).is_some_and(|i| i < mine);
            if is_ahead {
                // Size ahead leaves; once none is left, the owed size fills.
                released.push(id);
            } else if traded > 0 {
                if self.ahead(id).unwrap() > 0 {
                    let i = id.0 as usize;
                    let owe = if self.share {
                        traded
                            .min(pool)
                            .min(self.remaining[i].saturating_sub(self.owed[i]))
                    } else {
                        traded
                    };
                    self.owed[i] += owe;
                    self.spend(&mut pool, owe, traded);
                } else {
                    self.cov.queue_fills += 1;
                    let f = self.fill(id, block, e.ts_ns, traded.min(avail));
                    self.spend(&mut pool, f, traded);
                }
            }
        }
        self.apply(e);
        if self.impact && matches!(e.kind, EventKind::Add { .. }) {
            // A crossing taker rests only the quantity our makers left.
            self.eff.insert(e.oid, pool);
        }
        for id in released {
            if self.ahead(id) == Some(0) && self.owed[id.0 as usize] > 0 {
                let owed = std::mem::take(&mut self.owed[id.0 as usize]);
                self.cov.owed_released += 1;
                self.fill(id, block, e.ts_ns, owed);
            }
        }
    }

    /// Size an event trades against its historical order of `size`: in
    /// impact mode, what the fill takes off the order's effective size.
    fn traded(&mut self, e: &Event, size: u64) -> u64 {
        let raw = match e.kind {
            EventKind::Fill { before, after } => before.0 - after.0,
            EventKind::Remove {
                reason: RemoveReason::Fill,
            } => size,
            _ => 0,
        };
        if !self.impact {
            return raw;
        }
        let eff = self.eff.get(&e.oid).copied().unwrap_or(0);
        let traded = match e.kind {
            EventKind::Fill { before, after } => eff - eff.saturating_sub(before.0 - after.0),
            EventKind::Remove {
                reason: RemoveReason::Fill,
            } => eff,
            _ => 0,
        };
        self.cov.depleted_fills += u64::from(traded < raw);
        traded
    }

    /// Apply a historical event to the book (filled hypothetical orders
    /// have left it, so look the order up again).
    fn apply(&mut self, e: &Event) {
        let at = self.hist_position(e.oid);
        match e.kind {
            EventKind::Add { sz, .. } => {
                self.book.push(Entry::Hist(e.oid, e.side, e.px, sz.0));
                self.eff.insert(e.oid, sz.0);
            }
            EventKind::Fill { before, after } | EventKind::Resize { before, after } => {
                if let Entry::Hist(_, _, _, sz) = &mut self.book[at.unwrap()] {
                    *sz = after.0;
                }
                let eff = self.eff.get_mut(&e.oid).unwrap();
                *eff = eff.saturating_sub(before.0 - after.0);
            }
            EventKind::Remove { .. } => {
                self.book.remove(at.unwrap());
                self.eff.remove(&e.oid);
            }
        }
    }

    /// Shared flow: of the `held` lots owed to an order before it filled,
    /// those that no longer fit it go back to the flow.
    fn give_back(&mut self, id: OrderId, held: u64, pool: &mut u64) {
        if self.share {
            let i = id.0 as usize;
            self.owed[i] = held.min(self.remaining[i]);
            *pool += held - self.owed[i];
        }
    }

    /// Shared flow: `used` of the event's flow is gone; count when an
    /// order got less than the event offered.
    fn spend(&mut self, pool: &mut u64, used: u64, offered: u64) {
        if self.share {
            if *pool < offered {
                self.cov.shared_flow += 1;
                self.cov.shared_flow_no_impact += u64::from(!self.impact);
            }
            *pool -= used;
        }
    }
}
