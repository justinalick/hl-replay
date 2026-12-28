//! Hash maps keyed by order id that keep neighbouring ids together.
//!
//! Hyperliquid hands out order ids in sequence, and most orders live for
//! well under a second, so at any moment the join and the reconciler look
//! up ids close to the newest one. `FxHash` scatters neighbouring ids
//! across the whole table, and over an hour's 1.5 million orders (a table
//! of tens of MB) nearly every lookup then misses the processor's cache.
//! Here a run of 65,536 neighbouring ids keeps its order in the table, so
//! the ids in use sit side by side and stay in cache. Where each run lands
//! is mixed from the rest of the id, and so is the 7-bit tag the table
//! compares first: ids that share their low bits (multiples of 2^32, say)
//! spread out like any others.
//!
//! For maps over a whole window only. The book's own index is small and
//! keeps `FxHash`.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

/// See the module docs. Only `u64` keys.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct OidHasher(u64);

impl Hasher for OidHasher {
    fn write(&mut self, bytes: &[u8]) {
        // Not used for `u64` keys; kept correct for any other.
        for &b in bytes {
            self.0 = (self.0.rotate_left(8) ^ u64::from(b)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }

    fn write_u64(&mut self, x: u64) {
        self.0 = x;
    }

    fn finish(&self) -> u64 {
        // The table takes the bucket from the low bits and its tag from the
        // top seven. Where a run lands is the run's number put through the
        // splitmix64 finalizer, so no pattern in the ids piles runs up.
        const TAG: u64 = 0xFE00_0000_0000_0000;
        let mut z = self.0 >> 16;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let tag = self.0.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        (self.0.wrapping_add(z) & !TAG) | (tag & TAG)
    }
}

pub(crate) type OidBuildHasher = BuildHasherDefault<OidHasher>;
/// A map from order id that keeps neighbouring ids together.
pub(crate) type OidMap<V> = HashMap<u64, V, OidBuildHasher>;
/// A set of order ids that keeps neighbouring ids together.
pub(crate) type OidSet = HashSet<u64, OidBuildHasher>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::BuildHasher;

    #[test]
    fn neighbours_stay_together_and_differ_in_tag() {
        let h = |x: u64| OidBuildHasher::default().hash_one(x);
        let bucket = |x: u64| h(x) & 0xFFFF_FFFF;
        // Inside one run of 65,536 ids, neighbours are neighbours.
        let id: u64 = 500_658_577_516 / 65_536 * 65_536;
        assert_eq!(bucket(id + 2) - bucket(id + 1), 1);
        assert_eq!(bucket(id + 60_000) - bucket(id + 1), 59_999);
        // Tags of a run of ids are spread over the 128 values.
        let tags: HashSet<u64> = (0..1024u64).map(|i| h(5_000_000_000 + i) >> 57).collect();
        assert!(tags.len() > 100, "{}", tags.len());
    }

    /// With the bucket taken from the id alone, ids that share their low
    /// bits all landed in one place and a map of 80,000 took 0.75 s to fill.
    #[test]
    fn ids_that_share_their_low_bits_spread_out() {
        let h = |x: u64| OidBuildHasher::default().hash_one(x);
        for shift in [16, 20, 32, 40] {
            let buckets: HashSet<u64> = (0..4096u64).map(|i| h(i << shift) & 0xFFFF).collect();
            assert!(buckets.len() > 3500, "shift {shift}: {}", buckets.len());
        }
    }

    #[test]
    fn behaves_as_a_map() {
        let mut m: OidMap<u32> = OidMap::default();
        for i in 0..100_000u64 {
            m.insert(i * 7 + (1 << 40), u32::try_from(i).unwrap());
        }
        for i in 0..100_000u64 {
            assert_eq!(
                m.get(&(i * 7 + (1 << 40))),
                Some(&u32::try_from(i).unwrap())
            );
        }
        assert_eq!(m.len(), 100_000);
        assert!(!m.contains_key(&3));
    }
}
