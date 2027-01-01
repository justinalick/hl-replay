//! Price index for one side of the book (DESIGN.md section 8).
//!
//! A `Vec` of levels sorted so the best price is at the end. Most activity is
//! near the touch, so inserting or removing a level moves only the few levels
//! better than it, and lookups are a binary search. Unlike `BTreeMap`, it
//! never allocates once its capacity covers the number of live levels, which
//! keeps the replay hot path allocation-free (verified in `tests/alloc.rs`).

use crate::event::Side;
use crate::num::Px;

/// Sorted levels for one side. `V` is the per-level payload.
#[derive(Debug)]
pub struct SortedLevels<V> {
    side: Side,
    // Ascending keys put the best level last. Bitwise inversion reverses
    // signed price order for asks and is its own inverse, even at i64::MIN.
    v: Vec<(i64, V)>,
}

/// A copy keeps the room the original has reserved; a derived `Clone` would
/// drop it.
impl<V: Clone> Clone for SortedLevels<V> {
    fn clone(&self) -> Self {
        let mut v = Vec::with_capacity(self.v.capacity());
        v.extend_from_slice(&self.v);
        Self { side: self.side, v }
    }
}

impl<V> SortedLevels<V> {
    /// Empty index for `side` with room for `cap` levels.
    pub fn with_capacity(side: Side, cap: usize) -> Self {
        Self {
            side,
            v: Vec::with_capacity(cap),
        }
    }

    /// Bytes reserved on the heap.
    pub(crate) fn heap_bytes(&self) -> usize {
        self.v.capacity() * size_of::<(i64, V)>()
    }

    /// Levels the index can hold before its storage grows.
    #[cfg(test)]
    pub(crate) fn capacity(&self) -> usize {
        self.v.capacity()
    }

    fn key(&self, px: Px) -> i64 {
        match self.side {
            Side::Bid => px.0,
            Side::Ask => !px.0,
        }
    }

    fn px(&self, key: i64) -> Px {
        match self.side {
            Side::Bid => Px(key),
            Side::Ask => Px(!key),
        }
    }

    fn find(&self, px: Px) -> Result<usize, usize> {
        let k = self.key(px);
        // Search from the best end first: most lookups are near the touch.
        let n = self.v.len();
        if n > 0 {
            let best = self.v[n - 1].0;
            match k.cmp(&best) {
                std::cmp::Ordering::Equal => return Ok(n - 1),
                std::cmp::Ordering::Greater => return Err(n),
                std::cmp::Ordering::Less => {}
            }
        }
        self.v.binary_search_by_key(&k, |e| e.0)
    }

    /// Level at `px`.
    pub fn get(&self, px: Px) -> Option<&V> {
        self.find(px).ok().map(|i| &self.v[i].1)
    }

    /// Mutable level at `px`.
    pub fn get_mut(&mut self, px: Px) -> Option<&mut V> {
        self.find(px).ok().map(|i| &mut self.v[i].1)
    }

    /// Level at `px`, inserting `make()` if absent.
    pub fn get_or_insert_with(&mut self, px: Px, make: impl FnOnce() -> V) -> &mut V {
        let i = match self.find(px) {
            Ok(i) => i,
            Err(i) => {
                let k = self.key(px);
                self.v.insert(i, (k, make()));
                i
            }
        };
        &mut self.v[i].1
    }

    /// Remove the level at `px`.
    pub fn remove(&mut self, px: Px) -> Option<V> {
        self.find(px).ok().map(|i| self.v.remove(i).1)
    }

    /// Best price.
    pub fn best(&self) -> Option<Px> {
        self.v.last().map(|e| self.px(e.0))
    }

    /// Levels best first.
    pub fn iter_best_first(&self) -> impl Iterator<Item = (Px, &V)> {
        self.v.iter().rev().map(|e| (self.px(e.0), &e.1))
    }

    /// Number of levels.
    pub fn len(&self) -> usize {
        self.v.len()
    }

    /// True when empty.
    pub fn is_empty(&self) -> bool {
        self.v.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn best_is_highest_bid_and_lowest_ask() {
        let mut b = SortedLevels::with_capacity(Side::Bid, 4);
        let mut a = SortedLevels::with_capacity(Side::Ask, 4);
        for p in [100, 98, 99] {
            *b.get_or_insert_with(Px(p), || 0) += 1;
            *a.get_or_insert_with(Px(p + 5), || 0) += 1;
        }
        assert_eq!(b.best(), Some(Px(100)));
        assert_eq!(a.best(), Some(Px(103)));
        let order: Vec<i64> = a.iter_best_first().map(|(p, _)| p.0).collect();
        assert_eq!(order, vec![103, 104, 105]);
        assert_eq!(b.remove(Px(100)), Some(1));
        assert_eq!(b.best(), Some(Px(99)));
        assert!(b.get(Px(100)).is_none());
    }

    #[test]
    fn signed_price_extremes_round_trip_and_sort_on_both_sides() {
        for side in [Side::Bid, Side::Ask] {
            let mut levels = SortedLevels::with_capacity(side, 5);
            for price in [0, i64::MAX, -1, i64::MIN, 1] {
                let px = Px(price);
                assert_eq!(levels.px(levels.key(px)), px);
                levels.get_or_insert_with(px, || price);
            }
            let mut expected = [i64::MIN, -1, 0, 1, i64::MAX];
            if side == Side::Bid {
                expected.reverse();
            }
            let order: Vec<_> = levels.iter_best_first().map(|(px, _)| px.0).collect();
            assert_eq!(order, expected);
            for price in expected {
                let px = Px(price);
                assert_eq!(levels.best(), Some(px));
                assert_eq!(levels.get(px), Some(&price));
                assert_eq!(levels.remove(px), Some(price));
                assert_eq!(levels.get(px), None);
            }
            assert_eq!(levels.best(), None);
        }
    }

    #[test]
    fn a_better_price_goes_past_the_best_entry_without_displacing_it() {
        for side in [Side::Bid, Side::Ask] {
            let mut levels = SortedLevels::with_capacity(side, 3);
            let better = Px(if side == Side::Bid {
                i64::MAX
            } else {
                i64::MIN
            });
            levels.get_or_insert_with(Px(0), || 1);
            assert_eq!(levels.find(better), Err(1));
            assert_eq!(levels.remove(better), None);
            levels.get_or_insert_with(better, || 2);
            assert_eq!(levels.best(), Some(better));
            assert_eq!(levels.get_or_insert_with(better, || 3), &2);
            assert_eq!(levels.remove(better), Some(2));
            assert_eq!(levels.best(), Some(Px(0)));
        }
    }

    #[test]
    fn counts_its_levels() {
        let mut asks = SortedLevels::with_capacity(Side::Ask, 2);
        assert!(asks.is_empty());
        assert_eq!((asks.len(), asks.best()), (0, None));
        for p in [7, 7, 8] {
            *asks.get_or_insert_with(Px(p), || 0) += 1;
        }
        assert!(!asks.is_empty());
        assert_eq!(asks.len(), 2);
        assert_eq!(asks.get(Px(7)), Some(&2));
        assert_eq!(asks.remove(Px(7)), Some(2));
        assert_eq!(asks.remove(Px(7)), None);
        assert_eq!(asks.remove(Px(8)), Some(1));
        assert!(asks.is_empty());
    }
}
