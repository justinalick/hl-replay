//! Which tracked queues an event can reach, by price.
//!
//! A [`crate::sim::Queue`] at one side and price is changed only by an
//! event of its side at its price, by a trade of its side at a worse price
//! (the flow printed through it), or by an order coming to rest on the
//! other side at a price that crosses it. Everything else that
//! happens in the book leaves it alone, and that is nearly everything. So
//! code that follows many queues at once keeps them here and offers an
//! event only to those it can reach, instead of to all of them.

use std::collections::BTreeMap;

use crate::event::{Event, EventKind, Side};
use crate::num::Px;

/// Keys of tracked queues by side and price. The order of the keys at one
/// price is not kept.
#[derive(Clone, Debug)]
pub(crate) struct PriceIndex<K> {
    bids: BTreeMap<Px, Vec<K>>,
    asks: BTreeMap<Px, Vec<K>>,
}

impl<K> Default for PriceIndex<K> {
    fn default() -> Self {
        Self {
            bids: BTreeMap::new(),
            asks: BTreeMap::new(),
        }
    }
}

impl<K: Copy + Eq> PriceIndex<K> {
    /// Queues at one exact level, in no particular order.
    pub(crate) fn level(&self, side: Side, px: Px) -> &[K] {
        let levels = match side {
            Side::Bid => &self.bids,
            Side::Ask => &self.asks,
        };
        levels.get(&px).map_or(&[], Vec::as_slice)
    }

    fn side(&mut self, side: Side) -> &mut BTreeMap<Px, Vec<K>> {
        match side {
            Side::Bid => &mut self.bids,
            Side::Ask => &mut self.asks,
        }
    }

    /// Track `key`, a queue on `side` at `px`.
    pub(crate) fn insert(&mut self, side: Side, px: Px, key: K) {
        self.side(side).entry(px).or_default().push(key);
    }

    /// Stop tracking `key`, inserted with the same side and price.
    pub(crate) fn remove(&mut self, side: Side, px: Px, key: K) {
        let levels = self.side(side);
        let Some(level) = levels.get_mut(&px) else {
            return;
        };
        if let Some(i) = level.iter().position(|&k| k == key) {
            level.swap_remove(i);
        }
        if level.is_empty() {
            levels.remove(&px);
        }
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.bids.is_empty() && self.asks.is_empty()
    }

    /// Call `f` once for every queue that `e`, which trades `traded` lots,
    /// may change: every case of [`crate::sim::Queue::on_flow`], which
    /// decides what the event does to it.
    pub(crate) fn reached(&self, e: &Event, traded: u64, mut f: impl FnMut(K)) {
        let (own, other) = match e.side {
            Side::Bid => (&self.bids, &self.asks),
            Side::Ask => (&self.asks, &self.bids),
        };
        let mut all = |level: &Vec<K>| level.iter().copied().for_each(&mut f);
        if traded > 0 {
            // At the event's price, and at every better one.
            match e.side {
                Side::Bid => own.range(e.px..).for_each(|(_, l)| all(l)),
                Side::Ask => own.range(..=e.px).for_each(|(_, l)| all(l)),
            }
        } else if let Some(l) = own.get(&e.px) {
            all(l);
        }
        // Whether a crossing add takes is the queue's rule, not this one's.
        if matches!(e.kind, EventKind::Add { .. }) {
            match e.side {
                Side::Bid => other.range(..=e.px).for_each(|(_, l)| all(l)),
                Side::Ask => other.range(e.px..).for_each(|(_, l)| all(l)),
            }
        }
    }
}
