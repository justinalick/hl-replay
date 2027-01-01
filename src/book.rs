//! Order-ID keyed L4 book with FIFO levels (DESIGN.md sections 3 and 8).
//!
//! Orders live in a slab (`Vec<Node>` plus a free list) and each price level
//! is an intrusive doubly linked list through the slab, so append, cancel and
//! `insert_before` are O(1) once the order is found by oid.

use std::fmt;

use rustc_hash::FxHashMap;

use crate::event::{Event, EventKind, Side};
use crate::levels::SortedLevels;
use crate::num::{Px, Sz};

const NIL: u32 = u32::MAX;

#[derive(Clone, Copy, Debug)]
struct Node {
    oid: u64,
    side: Side,
    px: Px,
    sz: Sz,
    prev: u32,
    next: u32,
}

/// Aggregate state of one price level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    head: u32,
    tail: u32,
    /// Sum of order sizes.
    pub total: u64,
    /// Number of orders.
    pub count: u32,
}

/// A rejected book operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BookError {
    /// `add` for an oid already on the book.
    DuplicateOid(u64),
    /// Operation on an oid not on the book.
    UnknownOid(u64),
    /// `insert_before` anchor missing or at another level.
    BadAnchor {
        /// Order being added.
        oid: u64,
        /// Anchor oid.
        anchor: u64,
    },
    /// Event side or price differs from the resting order.
    Mismatch {
        /// Order id.
        oid: u64,
        /// What differs.
        field: &'static str,
        /// Book value.
        book: String,
        /// Event value.
        event: String,
    },
    /// Fill whose `before` differs from the tracked size, or that grows the order.
    BadFill {
        /// Order id.
        oid: u64,
        /// Tracked size.
        tracked: Sz,
        /// Event `before`.
        before: Sz,
        /// Event `after`.
        after: Sz,
    },
    /// The order slab is full or the level would exceed `u64::MAX` lots.
    Capacity,
}

impl fmt::Display for BookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateOid(o) => write!(f, "add for oid {o}, which is already on the book"),
            Self::UnknownOid(o) => write!(f, "oid {o} is not on the book"),
            Self::BadAnchor { oid, anchor } => write!(
                f,
                "oid {oid}: insert_before anchor {anchor} not at the same level"
            ),
            Self::Mismatch {
                oid,
                field,
                book,
                event,
            } => write!(
                f,
                "oid {oid}: {field} is {book} on the book but {event} in the event"
            ),
            Self::BadFill {
                oid,
                tracked,
                before,
                after,
            } => {
                write!(
                    f,
                    "oid {oid}: fill {} -> {} but tracked size is {}",
                    before.0, after.0, tracked.0
                )
            }
            Self::Capacity => write!(f, "order slab full or price level size overflow"),
        }
    }
}

impl std::error::Error for BookError {}

/// Batch lookup bound to an immutable book. For deep levels, build a
/// prefix sum index on the fourth interior query, amortizing the scan across
/// subscribers. Dropping the borrow before mutation prevents stale ranks.
pub struct QueueIndex<'a> {
    book: &'a Book,
    hits: FxHashMap<(Side, Px), u8>,
    sums: FxHashMap<u64, Sz>,
}

impl QueueIndex<'_> {
    /// Lots ahead of a resting order, including any priority insertions.
    pub fn ahead(&mut self, oid: u64) -> Option<Sz> {
        if self.book.len() < 64 {
            return self.book.queue_ahead(oid);
        }
        if let Some(&size) = self.sums.get(&oid) {
            return Some(size);
        }
        let node = &self.book.nodes[*self.book.index.get(&oid)? as usize];
        let (side, px) = (node.side, node.px);
        if node.prev == NIL {
            return Some(Sz(0));
        }
        let level = self.book.level(side, px)?;
        if node.next == NIL {
            return Some(Sz(level.total - node.sz.0));
        }
        if level.count >= 64 {
            let hits = self.hits.entry((side, px)).or_default();
            *hits += 1;
            if *hits == 4 {
                self.sums.reserve(level.count as usize);
                let mut sum = 0;
                for (id, size) in self.book.iter_level_orders(side, px) {
                    self.sums.insert(id, Sz(sum));
                    sum += size.0;
                }
                return self.sums.get(&oid).copied();
            }
        }
        Some(self.book.sum_before(node.prev))
    }
}

/// One coin's L4 book.
#[derive(Debug)]
pub struct Book {
    nodes: Vec<Node>,
    free: Vec<u32>,
    index: FxHashMap<u64, u32>,
    bids: SortedLevels<Level>,
    asks: SortedLevels<Level>,
    /// Resting orders whose size is zero (filled, not yet removed).
    zero_sized: usize,
}

/// A copy keeps the room the original has reserved ([`Book::with_capacity`]),
/// so a replay on a copy of a seeded book does not reallocate either. A
/// derived `Clone` would copy the contents and drop the spare room.
impl Clone for Book {
    fn clone(&self) -> Self {
        let mut nodes = Vec::with_capacity(self.nodes.capacity());
        nodes.extend_from_slice(&self.nodes);
        let mut free = Vec::with_capacity(self.free.capacity());
        free.extend_from_slice(&self.free);
        Self {
            nodes,
            free,
            index: self.index.clone(),
            bids: self.bids.clone(),
            asks: self.asks.clone(),
            zero_sized: self.zero_sized,
        }
    }
}

/// One order in a snapshot: `(oid, size)`.
pub type SnapOrder = (u64, Sz);

/// Full L4 state: per side, levels best first, orders in queue order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Bid levels, highest price first.
    pub bids: Vec<(Px, Vec<SnapOrder>)>,
    /// Ask levels, lowest price first.
    pub asks: Vec<(Px, Vec<SnapOrder>)>,
}

impl Snapshot {
    /// First difference against `other`, as readable text, or `None` if equal.
    pub fn diff(&self, other: &Self) -> Option<String> {
        for (name, a, b) in [
            ("bid", &self.bids, &other.bids),
            ("ask", &self.asks, &other.asks),
        ] {
            for i in 0..a.len().max(b.len()) {
                match (a.get(i), b.get(i)) {
                    (Some(x), Some(y)) if x == y => {}
                    (Some((px, xo)), Some((py, yo))) if px == py => {
                        return Some(format!(
                            "{name} level {} (px {}): rebuilt {xo:?}\n  expected {yo:?}",
                            i, px.0
                        ));
                    }
                    (x, y) => {
                        return Some(format!(
                            "{name} level {i}: rebuilt px {:?}, expected px {:?}",
                            x.map(|l| l.0.0),
                            y.map(|l| l.0.0)
                        ));
                    }
                }
            }
        }
        None
    }
}

impl Book {
    /// Empty book with room for `orders` live orders and `levels` live
    /// price levels per side before any reallocation.
    pub fn with_capacity(orders: usize, levels: usize) -> Self {
        Self {
            nodes: Vec::with_capacity(orders),
            free: Vec::with_capacity(orders),
            // Twice the order count, so tombstones from removals are cleared
            // by in-place rehashing instead of a reallocation.
            index: FxHashMap::with_capacity_and_hasher(
                orders.saturating_mul(2),
                rustc_hash::FxBuildHasher,
            ),
            bids: SortedLevels::with_capacity(Side::Bid, levels),
            asks: SortedLevels::with_capacity(Side::Ask, levels),
            zero_sized: 0,
        }
    }

    fn levels(&mut self, side: Side) -> &mut SortedLevels<Level> {
        match side {
            Side::Bid => &mut self.bids,
            Side::Ask => &mut self.asks,
        }
    }

    fn levels_ref(&self, side: Side) -> &SortedLevels<Level> {
        match side {
            Side::Bid => &self.bids,
            Side::Ask => &self.asks,
        }
    }

    /// Apply one event.
    ///
    /// # Errors
    ///
    /// Returns [`BookError`] if the event does not fit the book: an add of a resting oid,
    /// a fill or remove of an unknown oid, a side or price that differs from the resting
    /// order, or a fill whose `before` differs from the tracked size.
    pub fn apply(&mut self, e: &Event) -> Result<(), BookError> {
        match e.kind {
            EventKind::Add { sz, insert_before } => {
                self.add(e.oid, e.side, e.px, sz, insert_before)
            }
            EventKind::Fill { before, after } | EventKind::Resize { before, after } => {
                let slot = *self.index.get(&e.oid).ok_or(BookError::UnknownOid(e.oid))? as usize;
                Self::check_identity(&self.nodes[slot], e)?;
                self.fill_slot(slot, before, after)
            }
            EventKind::Remove { .. } => {
                let std::collections::hash_map::Entry::Occupied(entry) = self.index.entry(e.oid)
                else {
                    return Err(BookError::UnknownOid(e.oid));
                };
                Self::check_identity(&self.nodes[*entry.get() as usize], e)?;
                let slot = entry.remove();
                self.unlink(slot);
                Ok(())
            }
        }
    }

    fn check_identity(n: &Node, e: &Event) -> Result<(), BookError> {
        if n.side != e.side {
            return Err(BookError::Mismatch {
                oid: e.oid,
                field: "side",
                book: format!("{:?}", n.side),
                event: format!("{:?}", e.side),
            });
        }
        if n.px != e.px {
            return Err(BookError::Mismatch {
                oid: e.oid,
                field: "px",
                book: n.px.0.to_string(),
                event: e.px.0.to_string(),
            });
        }
        Ok(())
    }

    /// Rest an order at the back of its level, or directly in front of `insert_before`.
    ///
    /// # Errors
    ///
    /// Returns [`BookError::DuplicateOid`] if `oid` already rests,
    /// [`BookError::BadAnchor`] if `insert_before` is not resting at the same side and
    /// price, and [`BookError::Capacity`] if the slab is full or the level's
    /// total size would overflow. A rejected add leaves the book unchanged.
    pub fn add(
        &mut self,
        oid: u64,
        side: Side,
        px: Px,
        sz: Sz,
        insert_before: Option<u64>,
    ) -> Result<(), BookError> {
        if self.index.contains_key(&oid) {
            return Err(BookError::DuplicateOid(oid));
        }
        let anchor = match insert_before {
            Some(a) => {
                let slot = *self
                    .index
                    .get(&a)
                    .ok_or(BookError::BadAnchor { oid, anchor: a })?;
                let n = &self.nodes[slot as usize];
                if n.side != side || n.px != px {
                    return Err(BookError::BadAnchor { oid, anchor: a });
                }
                Some(slot)
            }
            None => None,
        };
        // Check slot capacity before creating a level, and leave the free
        // list untouched until we know the level can hold the new size.
        let slot = if let Some(&s) = self.free.last() {
            s
        } else {
            u32::try_from(self.nodes.len())
                .ok()
                .filter(|&s| s != NIL)
                .ok_or(BookError::Capacity)?
        };
        let levels = match side {
            Side::Bid => &mut self.bids,
            Side::Ask => &mut self.asks,
        };
        let level = levels.get_or_insert_with(px, || Level {
            head: NIL,
            tail: NIL,
            total: 0,
            count: 0,
        });
        let total = level.total.checked_add(sz.0).ok_or(BookError::Capacity)?;
        let (prev, next) = match anchor {
            Some(a) => (self.nodes[a as usize].prev, a),
            None => (level.tail, NIL),
        };
        let node = Node {
            oid,
            side,
            px,
            sz,
            prev,
            next,
        };
        if self.free.pop().is_some() {
            self.nodes[slot as usize] = node;
        } else {
            self.nodes.push(node);
        }
        self.index.insert(oid, slot);
        if prev == NIL {
            level.head = slot;
        } else {
            self.nodes[prev as usize].next = slot;
        }
        if next == NIL {
            level.tail = slot;
        } else {
            self.nodes[next as usize].prev = slot;
        }
        level.total = total;
        level.count += 1;
        self.zero_sized += usize::from(sz.0 == 0);
        Ok(())
    }

    /// Partial fill: size goes from `before` (must equal the tracked size) to `after`.
    ///
    /// # Errors
    ///
    /// Returns [`BookError::UnknownOid`] if `oid` does not rest, and
    /// [`BookError::BadFill`] if `before` differs from the tracked size or `after` is
    /// larger than `before`.
    pub fn fill(&mut self, oid: u64, before: Sz, after: Sz) -> Result<(), BookError> {
        let slot = *self.index.get(&oid).ok_or(BookError::UnknownOid(oid))? as usize;
        self.fill_slot(slot, before, after)
    }

    fn fill_slot(&mut self, slot: usize, before: Sz, after: Sz) -> Result<(), BookError> {
        let n = self.nodes[slot];
        let oid = n.oid;
        if n.sz != before || after > before {
            return Err(BookError::BadFill {
                oid,
                tracked: n.sz,
                before,
                after,
            });
        }
        self.nodes[slot].sz = after;
        self.zero_sized += usize::from(after.0 == 0 && before.0 > 0);
        let level = self
            .levels(n.side)
            .get_mut(n.px)
            .expect("level of a live order exists");
        level.total -= before.0 - after.0;
        Ok(())
    }

    /// Remove an order; returns its last size.
    ///
    /// # Errors
    ///
    /// Returns [`BookError::UnknownOid`] if `oid` does not rest.
    pub fn remove(&mut self, oid: u64) -> Result<Sz, BookError> {
        let slot = self.index.remove(&oid).ok_or(BookError::UnknownOid(oid))?;
        Ok(self.unlink(slot))
    }

    fn unlink(&mut self, slot: u32) -> Sz {
        let n = self.nodes[slot as usize];
        if n.prev != NIL {
            self.nodes[n.prev as usize].next = n.next;
        }
        if n.next != NIL {
            self.nodes[n.next as usize].prev = n.prev;
        }
        let levels = self.levels(n.side);
        let level = levels.get_mut(n.px).expect("level of a live order exists");
        if level.head == slot {
            level.head = n.next;
        }
        if level.tail == slot {
            level.tail = n.prev;
        }
        level.total -= n.sz.0;
        level.count -= 1;
        if level.count == 0 {
            levels.remove(n.px);
        }
        self.zero_sized -= usize::from(n.sz.0 == 0);
        self.free.push(slot);
        n.sz
    }

    /// Best bid price: the highest price with size resting.
    ///
    /// The data lists a fill to zero and the removal of the filled order as
    /// two events, so inside a block a level can hold only orders of size
    /// zero. Such a level has nothing to trade against and is skipped.
    pub fn best_bid(&self) -> Option<Px> {
        Self::best(&self.bids)
    }

    /// Best ask price: the lowest price with size resting (see
    /// [`Self::best_bid`]).
    pub fn best_ask(&self) -> Option<Px> {
        Self::best(&self.asks)
    }

    fn best(levels: &SortedLevels<Level>) -> Option<Px> {
        levels
            .iter_best_first()
            .find(|(_, l)| l.total > 0)
            .map(|(px, _)| px)
    }

    /// Number of resting orders of size zero: orders a fill has emptied
    /// whose removal has not been applied yet. Zero between blocks.
    pub fn zero_size_orders(&self) -> usize {
        self.zero_sized
    }

    /// Bytes reserved on the heap (the index's table is estimated).
    pub fn heap_bytes(&self) -> usize {
        self.nodes.capacity() * size_of::<Node>()
            + self.free.capacity() * size_of::<u32>()
            + (self.index.capacity() * 8 / 7).next_power_of_two() * (size_of::<(u64, u32)>() + 1)
            + self.bids.heap_bytes()
            + self.asks.heap_bytes()
    }

    /// Orders the book can hold before its storage grows.
    #[cfg(test)]
    pub(crate) fn order_capacity(&self) -> usize {
        self.nodes
            .capacity()
            .min(self.free.capacity())
            .min(self.index.capacity())
    }

    /// Price levels each side can hold before its storage grows.
    #[cfg(test)]
    pub(crate) fn level_capacity(&self) -> usize {
        self.bids.capacity().min(self.asks.capacity())
    }

    /// Number of resting orders.
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// True when no orders rest.
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// True when the oid rests on the book.
    pub fn contains(&self, oid: u64) -> bool {
        self.index.contains_key(&oid)
    }

    /// Side, price and size of a resting order.
    pub fn order(&self, oid: u64) -> Option<(Side, Px, Sz)> {
        self.index.get(&oid).map(|&s| {
            let n = &self.nodes[s as usize];
            (n.side, n.px, n.sz)
        })
    }

    /// Size of a resting order.
    pub fn size_of(&self, oid: u64) -> Option<Sz> {
        self.index.get(&oid).map(|&s| self.nodes[s as usize].sz)
    }

    /// Aggregate of one level.
    pub fn level(&self, side: Side, px: Px) -> Option<Level> {
        self.levels_ref(side).get(px).copied()
    }

    /// Levels of one side, best first, as `(price, aggregate)`. Inside a
    /// block this can include a level whose total is zero (see
    /// [`Self::best_bid`]).
    pub fn levels_best_first(&self, side: Side) -> impl Iterator<Item = (Px, Level)> + '_ {
        self.levels_ref(side)
            .iter_best_first()
            .map(|(px, l)| (px, *l))
    }

    /// Orders at one level in queue order.
    pub fn level_orders(&self, side: Side, px: Px) -> Vec<SnapOrder> {
        self.levels_ref(side)
            .get(px)
            .map_or_else(Vec::new, |l| self.copy_orders(l))
    }

    fn copy_orders(&self, level: &Level) -> Vec<SnapOrder> {
        let mut orders = Vec::with_capacity(level.count as usize);
        orders.extend(self.walk_orders(level.head));
        orders
    }

    /// Walk the linked queue without materializing a snapshot.
    pub fn iter_level_orders(&self, side: Side, px: Px) -> impl Iterator<Item = SnapOrder> + '_ {
        self.walk_orders(self.levels_ref(side).get(px).map_or(NIL, |l| l.head))
    }

    /// Read both the count and the queue head in one price lookup.
    pub(crate) fn counted_level_orders(
        &self,
        side: Side,
        px: Px,
    ) -> (usize, impl Iterator<Item = SnapOrder> + '_) {
        let (count, head) = self
            .levels_ref(side)
            .get(px)
            .map_or((0, NIL), |l| (l.count as usize, l.head));
        (count, self.walk_orders(head))
    }

    fn walk_orders(&self, mut slot: u32) -> impl Iterator<Item = SnapOrder> + '_ {
        std::iter::from_fn(move || {
            if slot == NIL {
                return None;
            }
            let node = &self.nodes[slot as usize];
            slot = node.next;
            Some((node.oid, node.sz))
        })
    }

    /// Start a group of queue queries against this book state.
    #[must_use]
    pub fn queue_index(&self) -> QueueIndex<'_> {
        QueueIndex {
            book: self,
            hits: FxHashMap::default(),
            sums: FxHashMap::default(),
        }
    }

    /// Walk from the newest position towards the front without copying the queue.
    pub(crate) fn iter_level_orders_rev(
        &self,
        side: Side,
        px: Px,
    ) -> impl Iterator<Item = SnapOrder> + '_ {
        let mut slot = self.levels_ref(side).get(px).map_or(NIL, |l| l.tail);
        std::iter::from_fn(move || {
            if slot == NIL {
                return None;
            }
            let node = &self.nodes[slot as usize];
            slot = node.prev;
            Some((node.oid, node.sz))
        })
    }

    /// Total size resting ahead of `oid` in its level.
    pub fn queue_ahead(&self, oid: u64) -> Option<Sz> {
        Some(self.sum_before(self.nodes[*self.index.get(&oid)? as usize].prev))
    }

    fn sum_before(&self, mut s: u32) -> Sz {
        let mut ahead = 0;
        while s != NIL {
            ahead += self.nodes[s as usize].sz.0;
            s = self.nodes[s as usize].prev;
        }
        Sz(ahead)
    }

    /// Full L4 snapshot.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            bids: self
                .bids
                .iter_best_first()
                .map(|(px, l)| (px, self.copy_orders(l)))
                .collect(),
            asks: self
                .asks
                .iter_best_first()
                .map(|(px, l)| (px, self.copy_orders(l)))
                .collect(),
        }
    }

    /// Check structural invariants: list links, level totals and counts, the
    /// oid index, the count of zero-size orders, and no level without
    /// orders. Returns the first problem found.
    ///
    /// # Errors
    ///
    /// Returns a description of the first broken invariant.
    pub fn check_structure(&self) -> Result<(), String> {
        let (mut seen, mut zero_sized) = (0usize, 0usize);
        for side in [Side::Bid, Side::Ask] {
            for (px, l) in self.levels_ref(side).iter_best_first() {
                let (count, zero) = self.check_level(side, px, l)?;
                seen += count as usize;
                zero_sized += zero;
            }
        }
        if seen != self.index.len() {
            return Err(format!(
                "index has {} oids, levels hold {seen}",
                self.index.len()
            ));
        }
        if zero_sized != self.zero_sized {
            return Err(format!(
                "{zero_sized} orders have size zero, the book counts {}",
                self.zero_sized
            ));
        }
        Ok(())
    }

    /// [`Self::check_structure`] for the levels at `touched` only: each
    /// one's list links, its orders' side, price and index entries, and its
    /// total and count. Returns how many orders of size zero those levels
    /// hold. A price with no level left has nothing to check. Name each
    /// level once: one named twice has its empty orders counted twice.
    ///
    /// Every operation on the book changes one level, so after a full check
    /// the levels a run of operations did not touch still hold. What this
    /// leaves to the next full check: that the levels together hold exactly
    /// the indexed orders. The book's own count of zero-size orders
    /// ([`Self::zero_size_orders`]) is the caller's to compare with the
    /// number returned, when it knows that no other level holds one.
    ///
    /// # Errors
    ///
    /// Returns a description of the first broken invariant.
    pub fn check_levels(&self, touched: &[(Side, Px)]) -> Result<usize, String> {
        let mut zero_sized = 0;
        for &(side, px) in touched {
            if let Some(l) = self.levels_ref(side).get(px) {
                zero_sized += self.check_level(side, px, l)?.1;
            }
        }
        Ok(zero_sized)
    }

    /// One level's invariants; returns its order count and how many of its
    /// orders have size zero.
    fn check_level(&self, side: Side, px: Px, l: &Level) -> Result<(u32, usize), String> {
        let (mut total, mut count, mut zero_sized, mut prev, mut s) =
            (0u64, 0u32, 0usize, NIL, l.head);
        while s != NIL {
            let Some(n) = self.nodes.get(s as usize) else {
                return Err(format!("{side:?} px {}: invalid order slot {s}", px.0));
            };
            if n.prev != prev || n.side != side || n.px != px || self.index.get(&n.oid) != Some(&s)
            {
                return Err(format!(
                    "{side:?} px {}: broken link or index at oid {}",
                    px.0, n.oid
                ));
            }
            total = total.checked_add(n.sz.0).ok_or_else(|| {
                format!(
                    "{side:?} px {}: order size sum overflow at oid {}",
                    px.0, n.oid
                )
            })?;
            count += 1;
            zero_sized += usize::from(n.sz.0 == 0);
            prev = s;
            s = n.next;
        }
        if prev != l.tail || total != l.total || count != l.count || count == 0 {
            return Err(format!(
                "{side:?} px {}: level says total {} count {}, orders sum to {total} over {count}",
                px.0, l.total, l.count
            ));
        }
        Ok((count, zero_sized))
    }
}

impl Default for Book {
    fn default() -> Self {
        Self::with_capacity(0, 0)
    }
}

#[cfg(test)]
impl Book {
    /// Break the count of emptied orders, so [`Self::check_structure`]
    /// fails. For tests of the code that relies on that check.
    pub(crate) fn corrupt_for_test(&mut self) {
        self.zero_sized += 1;
    }

    /// Break the total of the level at `px`, which must exist. For tests of
    /// what a check of other levels leaves unread.
    pub(crate) fn corrupt_level_for_test(&mut self, side: Side, px: Px) {
        let levels = match side {
            Side::Bid => &mut self.bids,
            Side::Ask => &mut self.asks,
        };
        levels.get_mut(px).expect("no level at that price").total += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The check of named levels finds a broken level when it is named, and
    /// reads no other. A price with no level passes. It counts the emptied
    /// orders of the levels it reads.
    #[test]
    fn check_levels_reads_the_named_levels_only() {
        let mut b = Book::with_capacity(8, 4);
        b.add(1, Side::Bid, Px(100), Sz(5), None).unwrap();
        b.add(2, Side::Bid, Px(100), Sz(3), None).unwrap();
        b.add(3, Side::Ask, Px(101), Sz(2), None).unwrap();
        let all = [
            (Side::Bid, Px(100)),
            (Side::Ask, Px(101)),
            (Side::Ask, Px(999)),
        ];
        assert_eq!(b.check_levels(&all), Ok(0));
        b.fill(3, Sz(2), Sz(0)).unwrap();
        assert_eq!(b.check_levels(&all), Ok(1));
        assert_eq!(b.check_levels(&[(Side::Bid, Px(100))]), Ok(0));
        assert_eq!(b.zero_size_orders(), 1);
        b.bids.get_mut(Px(100)).unwrap().total += 1;
        assert_eq!(b.check_levels(&[(Side::Ask, Px(101))]), Ok(1));
        assert!(b.check_levels(&all).unwrap_err().contains("px 100"));
        assert!(b.check_structure().is_err());
    }

    #[test]
    fn checks_report_links_outside_the_slab() {
        let mut b = Book::default();
        b.add(1, Side::Bid, Px(5), Sz(1), None).unwrap();
        b.add(2, Side::Ask, Px(6), Sz(2), None).unwrap();
        let slot = b.index[&1] as usize;
        for head in [false, true] {
            let mut broken = b.clone();
            if head {
                broken.bids.get_mut(Px(5)).unwrap().head = NIL - 1;
            } else {
                broken.nodes[slot].next = NIL - 1;
            }
            assert_eq!(broken.check_levels(&[(Side::Ask, Px(6))]), Ok(0));
            let err = broken.check_structure().unwrap_err();
            assert!(err.contains("px 5"), "{err}");
            assert_eq!(broken.check_levels(&[(Side::Bid, Px(5))]), Err(err));
        }
    }

    /// Up to 0.1.1 `Clone` was derived, and a copy had room for the orders
    /// it held and nothing more: the benchmarks, which replay on a copy of
    /// the seeded book, timed a book that grew as it went.
    #[test]
    fn a_copy_keeps_the_room_the_original_reserved() {
        let mut b = Book::with_capacity(100, 40);
        b.add(1, Side::Bid, Px(100), Sz(5), None).unwrap();
        b.add(2, Side::Ask, Px(101), Sz(5), None).unwrap();
        b.remove(2).unwrap();
        assert_eq!((b.order_capacity(), b.level_capacity()), (100, 40));
        let copy = b.clone();
        assert_eq!((copy.order_capacity(), copy.level_capacity()), (100, 40));
        assert_eq!(copy.snapshot(), b.snapshot());
        copy.check_structure().unwrap();
    }

    #[test]
    fn slot_reuse_rejects_mismatches_without_unlinking() {
        let mut b = Book::default();
        b.add(1, Side::Ask, Px(7), Sz(4), None).unwrap();
        b.remove(1).unwrap();
        b.add(2, Side::Bid, Px(5), Sz(8), None).unwrap();
        let mut e = Event {
            block: Some(9),
            ts_ns: 1,
            seq: 1,
            oid: 2,
            side: Side::Ask,
            px: Px(5),
            class: crate::event::Class::Cancel,
            kind: EventKind::Remove {
                reason: crate::event::RemoveReason::Cancel,
            },
        };
        assert!(matches!(b.apply(&e), Err(BookError::Mismatch { .. })));
        assert_eq!(b.size_of(2), Some(Sz(8)));
        e.side = Side::Bid;
        b.apply(&e).unwrap();
        assert!(b.is_empty());
        b.check_structure().unwrap();
    }

    #[test]
    fn snapshots_copy_each_queue_at_its_known_size() {
        let mut b = Book::default();
        b.add(1, Side::Bid, Px(0), Sz(3), None).unwrap();
        for id in 2..=6 {
            b.add(id, Side::Ask, Px(1), Sz(id), None).unwrap();
        }
        b.remove(3).unwrap();
        b.add(7, Side::Ask, Px(1), Sz(0), Some(4)).unwrap();
        let s = b.snapshot();
        assert_eq!(s.bids, [(Px(0), vec![(1, Sz(3))])]);
        assert_eq!(
            s.asks,
            [(
                Px(1),
                vec![(2, Sz(2)), (7, Sz(0)), (4, Sz(4)), (5, Sz(5)), (6, Sz(6))]
            )]
        );
        for (side, px, queue) in [
            (Side::Bid, Px(0), &s.bids[0].1),
            (Side::Ask, Px(1), &s.asks[0].1),
        ] {
            assert_eq!(queue.capacity(), queue.len());
            assert_eq!(&b.level_orders(side, px), queue);
        }
        assert_eq!(b.level_orders(Side::Ask, Px(0)), []);
    }

    #[test]
    fn fifo_cancel_fill_and_queue() {
        let mut b = Book::default();
        let p = Px(100);
        b.add(1, Side::Bid, p, Sz(5), None).unwrap();
        b.add(2, Side::Bid, p, Sz(3), None).unwrap();
        b.add(3, Side::Bid, p, Sz(2), None).unwrap();
        assert_eq!(b.queue_ahead(3), Some(Sz(8)));
        b.fill(1, Sz(5), Sz(1)).unwrap();
        b.remove(2).unwrap();
        assert_eq!(b.level_orders(Side::Bid, p), vec![(1, Sz(1)), (3, Sz(2))]);
        assert_eq!(b.level(Side::Bid, p).unwrap().total, 3);
        b.add(4, Side::Bid, p, Sz(7), Some(3)).unwrap();
        assert_eq!(
            b.level_orders(Side::Bid, p),
            vec![(1, Sz(1)), (4, Sz(7)), (3, Sz(2))]
        );
        b.check_structure().unwrap();
        b.remove(1).unwrap();
        b.remove(4).unwrap();
        assert!(!b.is_empty());
        b.remove(3).unwrap();
        assert!(b.is_empty() && b.best_bid().is_none());
        b.check_structure().unwrap();
    }

    #[test]
    fn deep_rank_index_tracks_priority_fills_and_reuse() {
        let mut b = Book::default();
        for oid in 1..=100 {
            b.add(oid, Side::Bid, Px(50), Sz(oid), None).unwrap();
        }
        b.add(101, Side::Bid, Px(50), Sz(3), Some(4)).unwrap();
        for round in 0..2 {
            let mut index = b.queue_index();
            for id in (1..=101).rev() {
                assert_eq!(index.ahead(id), b.queue_ahead(id));
            }
            assert_eq!(index.sums.len(), 101);
            assert_eq!(index.ahead(999), None);
            if round == 0 {
                b.fill(1, Sz(1), Sz(0)).unwrap();
                b.remove(2).unwrap();
                b.add(2, Side::Bid, Px(50), Sz(1), Some(90)).unwrap();
            }
        }
    }

    #[test]
    fn queue_edges_need_no_prefix_index() {
        let mut b = Book::default();
        for oid in 0..64 {
            b.add(oid, Side::Bid, Px(5), Sz(1), None).unwrap();
        }
        b.add(64, Side::Bid, Px(5), Sz(u64::MAX - 64), Some(0))
            .unwrap();
        b.fill(63, Sz(1), Sz(0)).unwrap();
        let mut index = b.queue_index();
        for _ in 0..8 {
            assert_eq!(index.ahead(64), Some(Sz(0)));
            assert_eq!(index.ahead(63), Some(Sz(u64::MAX - 1)));
        }
        assert_eq!(index.hits.len(), 0);
        assert_eq!(index.sums.len(), 0);
        for id in 1..=4 {
            assert_eq!(index.ahead(id), b.queue_ahead(id));
        }
        assert_eq!(index.sums.len(), 65);
    }

    #[test]
    fn best_prices_skip_levels_emptied_by_fills() {
        let mut b = Book::default();
        b.add(1, Side::Bid, Px(100), Sz(5), None).unwrap();
        b.add(2, Side::Bid, Px(99), Sz(3), None).unwrap();
        b.add(3, Side::Ask, Px(101), Sz(2), None).unwrap();
        assert_eq!((b.best_bid(), b.best_ask()), (Some(Px(100)), Some(Px(101))));
        // A sell fills order 1 to zero. Its removal is a separate event.
        b.fill(1, Sz(5), Sz(0)).unwrap();
        assert_eq!(b.zero_size_orders(), 1);
        assert_eq!(b.best_bid(), Some(Px(99)), "the emptied level is not a bid");
        assert_eq!(b.levels_best_first(Side::Bid).next().unwrap().0, Px(100));
        b.check_structure().unwrap();
        b.fill(3, Sz(2), Sz(0)).unwrap();
        assert_eq!((b.zero_size_orders(), b.best_ask()), (2, None));
        b.remove(1).unwrap();
        b.remove(3).unwrap();
        assert_eq!(b.zero_size_orders(), 0);
        assert_eq!((b.best_bid(), b.best_ask()), (Some(Px(99)), None));
        // An order added with size zero counts too.
        b.add(4, Side::Ask, Px(101), Sz(0), None).unwrap();
        assert_eq!((b.zero_size_orders(), b.best_ask()), (1, None));
        b.check_structure().unwrap();
    }

    /// The structure check is the last defense against a bug in the book
    /// itself, so each invariant it names must trip it.
    #[test]
    fn check_structure_catches_each_broken_invariant() {
        let healthy = || {
            let mut b = Book::default();
            b.add(1, Side::Bid, Px(100), Sz(5), None).unwrap();
            b.add(2, Side::Bid, Px(100), Sz(3), None).unwrap();
            b.add(3, Side::Ask, Px(101), Sz(2), None).unwrap();
            b.check_structure().unwrap();
            b
        };
        let broken = |b: &Book| b.check_structure().unwrap_err();

        let mut b = healthy(); // an order's size changes behind its level's back
        let slot = b.index[&1] as usize;
        b.nodes[slot].sz = Sz(4);
        assert!(broken(&b).contains("level says total 8"), "{}", broken(&b));

        let mut b = healthy(); // a level counts an order it does not hold
        b.bids.get_mut(Px(100)).unwrap().count += 1;
        assert!(broken(&b).contains("count 3"), "{}", broken(&b));

        let mut b = healthy(); // a back link is cut
        let slot = b.index[&2] as usize;
        b.nodes[slot].prev = NIL;
        assert!(broken(&b).contains("at oid 2"), "{}", broken(&b));

        let mut b = healthy(); // an order sits in the queue of another price
        let slot = b.index[&1] as usize;
        b.nodes[slot].px = Px(99);
        assert!(broken(&b).contains("at oid 1"), "{}", broken(&b));

        let mut b = healthy(); // an order sits in a queue of the other side
        let slot = b.index[&1] as usize;
        b.nodes[slot].side = Side::Ask;
        assert!(broken(&b).contains("at oid 1"), "{}", broken(&b));

        let mut b = healthy(); // the index points at another order's slot
        let slot = b.index[&1];
        b.index.insert(2, slot);
        assert!(broken(&b).contains("at oid 2"), "{}", broken(&b));

        let mut b = healthy(); // the index holds an oid that no level holds
        b.index.insert(9, 0);
        assert!(broken(&b).contains("index has 4 oids"), "{}", broken(&b));

        let mut b = healthy(); // the count of emptied orders drifts
        b.corrupt_for_test();
        assert!(broken(&b).contains("the book counts 1"), "{}", broken(&b));
    }

    #[test]
    fn checks_report_an_overflowing_order_sum() {
        let mut b = Book::default();
        b.add(1, Side::Ask, Px(5), Sz(u64::MAX - 1), None).unwrap();
        b.add(2, Side::Ask, Px(5), Sz(1), None).unwrap();
        b.check_structure().unwrap();
        // A corrupted total can agree modulo 2^64 with the wrong sizes.
        let slot = b.index[&2] as usize;
        b.nodes[slot].sz = Sz(3);
        b.asks.get_mut(Px(5)).unwrap().total = 1;
        let err = b.check_structure().unwrap_err();
        assert!(err.contains("overflow"), "{err}");
        assert_eq!(b.check_levels(&[(Side::Ask, Px(5))]), Err(err));
    }

    #[test]
    fn level_size_overflow_rejects_the_whole_add() {
        for side in [Side::Bid, Side::Ask] {
            let mut book = Book::default();
            let px = Px(5);
            book.add(1, side, px, Sz(u64::MAX), None).unwrap();
            let before = book.snapshot();
            assert_eq!(
                book.add(1, side, px, Sz(1), None),
                Err(BookError::DuplicateOid(1))
            );
            assert_eq!(
                book.add(2, side, px, Sz(1), Some(9)),
                Err(BookError::BadAnchor { oid: 2, anchor: 9 })
            );
            for anchor in [Some(1), None] {
                assert_eq!(
                    book.add(2, side, px, Sz(1), anchor),
                    Err(BookError::Capacity)
                );
                assert_eq!(book.snapshot(), before);
                assert_eq!(book.level(side, px).unwrap().total, u64::MAX);
                assert_eq!(book.queue_ahead(1), Some(Sz(0)));
                assert!(!book.contains(2));
                assert_eq!(book.nodes.len(), 1);
                book.check_structure().unwrap();
            }

            // A failed insert must leave a reusable slab slot available.
            book.add(3, side, Px(6), Sz(1), None).unwrap();
            let slot = book.index[&3];
            book.remove(3).unwrap();
            assert_eq!(
                book.add(2, side, px, Sz(1), Some(1)),
                Err(BookError::Capacity)
            );
            assert_eq!(book.free, [slot]);
            assert_eq!(book.snapshot(), before);
            book.fill(1, Sz(u64::MAX), Sz(u64::MAX - 1)).unwrap();
            book.add(2, side, px, Sz(1), Some(1)).unwrap();
            assert_eq!(book.index[&2], slot);
            assert_eq!(book.level(side, px).unwrap().total, u64::MAX);
            assert_eq!(book.queue_ahead(1), Some(Sz(1)));
            book.check_structure().unwrap();
        }
    }

    #[test]
    fn rejects_bad_operations() {
        let mut b = Book::default();
        b.add(1, Side::Ask, Px(10), Sz(5), None).unwrap();
        assert_eq!(
            b.add(1, Side::Ask, Px(10), Sz(5), None),
            Err(BookError::DuplicateOid(1))
        );
        assert_eq!(b.remove(9), Err(BookError::UnknownOid(9)));
        assert!(matches!(
            b.fill(1, Sz(4), Sz(1)),
            Err(BookError::BadFill { .. })
        ));
        assert!(matches!(
            b.fill(1, Sz(5), Sz(6)),
            Err(BookError::BadFill { .. })
        ));
        assert!(matches!(
            b.add(2, Side::Ask, Px(11), Sz(1), Some(1)),
            Err(BookError::BadAnchor { .. })
        ));
    }

    /// An event names its order's side and price. One that disagrees with
    /// the resting order is refused, whatever else it says.
    #[test]
    fn rejects_an_event_for_another_side_or_price() {
        let mut b = Book::default();
        b.add(1, Side::Ask, Px(10), Sz(5), None).unwrap();
        let fill = |side, px| Event {
            ts_ns: 0,
            block: None,
            seq: 0,
            oid: 1,
            side,
            px,
            kind: EventKind::Fill {
                before: Sz(5),
                after: Sz(4),
            },
            class: crate::event::Class::Taker,
        };
        for (side, px, field) in [(Side::Bid, Px(10), "side"), (Side::Ask, Px(11), "px")] {
            let err = b.apply(&fill(side, px)).unwrap_err();
            assert!(
                matches!(err, BookError::Mismatch { oid: 1, field: f, .. } if f == field),
                "{err}"
            );
        }
        assert_eq!(b.size_of(1), Some(Sz(5)), "a refused event changes nothing");
        b.apply(&fill(Side::Ask, Px(10))).unwrap();
        assert_eq!(b.size_of(1), Some(Sz(4)));
    }

    #[test]
    fn snapshot_diff_is_readable() {
        let mut b = Book::default();
        b.add(1, Side::Bid, Px(99), Sz(5), None).unwrap();
        b.add(2, Side::Ask, Px(101), Sz(5), None).unwrap();
        let mut expected = b.snapshot();
        assert_eq!(b.snapshot().diff(&expected), None);
        expected.bids[0].1[0].1 = Sz(4);
        let msg = b.snapshot().diff(&expected).unwrap();
        assert!(msg.contains("bid level 0 (px 99)"), "{msg}");
        // A level at another price, and a level that is missing.
        let mut expected = b.snapshot();
        expected.asks[0].0 = Px(102);
        assert_eq!(
            b.snapshot().diff(&expected).unwrap(),
            "ask level 0: rebuilt px Some(101), expected px Some(102)"
        );
        expected.asks.clear();
        assert_eq!(
            b.snapshot().diff(&expected).unwrap(),
            "ask level 0: rebuilt px Some(101), expected px None"
        );
    }
}
