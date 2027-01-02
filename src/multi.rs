//! Several markets in one replay (ROADMAP.md M30).
//!
//! Order ids are not unique across coins: the same oid can rest in two
//! books. So a multi-market replay is one [`Replay`] per market, each with
//! its own [`Book`], and an order is found by `(coin, oid)`. Hyperliquid
//! matches each coin's book on its own, so replaying them one block at a
//! time in height order (time order when heights are unavailable) gives
//! each book the same states as a one-coin replay. [`MultiReplay`] adds
//! the ordering, never a cross-coin effect.
//!
//! Each [`Replay`] should come from a verified source
//! ([`node::verified_replay`](crate::node::verified_replay),
//! [`reconcile::verified_replay`](crate::reconcile::verified_replay)), so
//! every coin is reconciled against its own checkpoints before it is
//! replayed here.
//!
//! The step is allocation-free: the next market comes from a heap that is
//! sized once.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;

use rustc_hash::FxHashMap;

use crate::book::Book;
use crate::event::Side;
use crate::market::Market;
use crate::num::{Px, Sz};
use crate::replay::{Block, Replay, ReplayError};

/// A problem building a [`MultiReplay`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MultiError {
    /// No markets.
    Empty,
    /// Two replays for the same coin.
    Duplicate(String),
    /// A replay already stopped on a gap or a book error.
    Failed(String),
}

impl fmt::Display for MultiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed(c) => write!(f, "market {c:?} already failed replay"),
            Self::Empty => f.write_str("a multi-market replay needs at least one market"),
            Self::Duplicate(c) => write!(f, "market {c:?} given twice"),
        }
    }
}

impl std::error::Error for MultiError {}

/// A block of one market, as [`MultiReplay::step`] applies it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarketBlock {
    /// Index of the market in [`MultiReplay::markets`].
    pub market: usize,
    /// The block, with ranges into that market's events.
    pub block: Block,
}

/// A replay error and the market it happened in.
#[derive(Clone, Debug, PartialEq)]
pub struct MarketError {
    /// Index of the market in [`MultiReplay::markets`].
    pub market: usize,
    /// The market's name.
    pub coin: String,
    /// The error.
    pub error: ReplayError,
}

impl fmt::Display for MarketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.coin, self.error)
    }
}

impl std::error::Error for MarketError {}

/// Order key in the heap: block height (zero for *all* markets when
/// heights are unavailable), block time, market index.
type Key = Reverse<(u64, u64, usize)>;

/// One replay per market, stepped together in block order.
#[derive(Debug)]
pub struct MultiReplay<'a> {
    markets: Vec<Market>,
    replays: Vec<Replay<'a>>,
    by_coin: FxHashMap<String, usize>,
    heap: BinaryHeap<Key>,
    by_time: bool,
    failure: Option<MarketError>,
}

impl<'a> MultiReplay<'a> {
    /// Replay `parts`, one `(market, replay)` per coin.
    ///
    /// # Errors
    ///
    /// Returns [`MultiError`] if `parts` is empty, names a coin twice, or
    /// contains a replay that already failed. Restart that market from a
    /// trusted checkpoint before rebuilding the merge.
    pub fn new(parts: Vec<(Market, Replay<'a>)>) -> Result<Self, MultiError> {
        if parts.is_empty() {
            return Err(MultiError::Empty);
        }
        let mut by_coin = FxHashMap::default();
        let mut markets = Vec::with_capacity(parts.len());
        let mut replays = Vec::with_capacity(parts.len());
        for (i, (m, r)) in parts.into_iter().enumerate() {
            if by_coin.insert(m.coin.clone(), i).is_some() {
                return Err(MultiError::Duplicate(m.coin));
            }
            if r.is_failed() {
                return Err(MultiError::Failed(m.coin));
            }
            markets.push(m);
            replays.push(r);
        }
        // Reassembling the same markets must not switch back to height
        // order after the last heightless block has been consumed.
        let by_time = replays.iter().any(Replay::saw_heightless);
        let mut multi = Self {
            markets,
            heap: BinaryHeap::with_capacity(replays.len()),
            by_time,
            replays,
            by_coin,
            failure: None,
        };
        for i in 0..multi.replays.len() {
            multi.queue_next(i);
        }
        Ok(multi)
    }

    fn queue_next(&mut self, i: usize) {
        let r = &self.replays[i];
        let Some(e) = r.events().get(r.position()) else {
            return;
        };
        // A heightless source (e.g. Oxford) shares only the block clock
        // with a node recording. Switch *all* keys together, once, reusing
        // the heap storage even if the first missing height comes mid-run.
        if !self.by_time && e.block.is_none() {
            self.by_time = true;
            let mut queued = std::mem::take(&mut self.heap).into_vec();
            for Reverse((height, _, _)) in &mut queued {
                *height = 0;
            }
            self.heap = BinaryHeap::from(queued);
        }
        let height = if self.by_time {
            0
        } else {
            e.block.unwrap_or_default()
        };
        self.heap.push(Reverse((height, e.ts_ns, i)));
    }

    /// The markets, in the order given.
    pub fn markets(&self) -> &[Market] {
        &self.markets
    }

    /// Index of the market named `coin`.
    pub fn index(&self, coin: &str) -> Option<usize> {
        self.by_coin.get(coin).copied()
    }

    /// The book of market `i`.
    ///
    /// # Panics
    ///
    /// Panics if `i` is out of range.
    pub fn book_at(&self, i: usize) -> &Book {
        self.replays[i].book()
    }

    /// The book of `coin`, if it is replayed.
    pub fn book(&self, coin: &str) -> Option<&Book> {
        self.index(coin).map(|i| self.book_at(i))
    }

    /// The replay of market `i`.
    ///
    /// # Panics
    ///
    /// Panics if `i` is out of range.
    pub fn replay_at(&self, i: usize) -> &Replay<'a> {
        &self.replays[i]
    }

    /// The order `oid` of `coin`: side, price and size, if it rests.
    pub fn order(&self, coin: &str, oid: u64) -> Option<(Side, Px, Sz)> {
        self.book(coin)?.order(oid)
    }

    /// Apply the next block of whichever market comes first: lowest block
    /// height, then lowest block time, then the market given first. From
    /// the first missing height onward all markets use block time, then
    /// input order. `None` when every market is done.
    ///
    /// An error ends the replay: every call after the first `Some(Err(_))`
    /// returns `None`.
    pub fn step(&mut self) -> Option<Result<MarketBlock, MarketError>> {
        if self.failure.is_some() {
            return None;
        }
        let Reverse((_, _, i)) = self.heap.pop()?;
        let r = &mut self.replays[i];
        match r.step()? {
            Ok(block) => {
                self.queue_next(i);
                Some(Ok(MarketBlock { market: i, block }))
            }
            Err(error) => {
                let failure = MarketError {
                    market: i,
                    coin: self.markets[i].coin.clone(),
                    error,
                };
                self.failure = Some(failure.clone());
                Some(Err(failure))
            }
        }
    }

    /// Run to the end, calling `on_block` with the market, its book and the
    /// block after each block. Returns the number of blocks applied.
    ///
    /// # Errors
    ///
    /// Returns the first [`MarketError`], including an earlier failed step.
    pub fn run(
        &mut self,
        mut on_block: impl FnMut(&Market, &Book, &MarketBlock),
    ) -> Result<u64, MarketError> {
        if let Some(err) = &self.failure {
            return Err(err.clone());
        }
        let mut n = 0;
        while let Some(b) = self.step() {
            let b = b?;
            on_block(&self.markets[b.market], self.replays[b.market].book(), &b);
            n += 1;
        }
        Ok(n)
    }

    /// Take the markets and their replays back.
    pub fn into_parts(self) -> Vec<(Market, Replay<'a>)> {
        self.markets.into_iter().zip(self.replays).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Class, Event, EventKind};
    use crate::replay::ReplayConfig;

    fn add(block: u64, oid: u64, px: i64) -> Event {
        Event {
            ts_ns: block * 1_000,
            block: Some(block),
            seq: 0,
            oid,
            side: Side::Bid,
            px: Px(px),
            kind: EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
            class: Class::Maker,
        }
    }

    fn cfg() -> ReplayConfig {
        ReplayConfig {
            check_heights: false,
            ..ReplayConfig::default()
        }
    }

    #[test]
    fn same_oid_in_two_markets_and_block_order() {
        // oid 7 rests in both markets, at different prices.
        let a = [add(1, 7, 100), add(3, 8, 101)];
        let b = [add(2, 7, 5)];
        let mut m = MultiReplay::new(vec![
            (
                Market::perp("SOL", 2),
                Replay::new(Book::default(), &a, cfg()),
            ),
            (
                Market::perp("xyz:T", 3),
                Replay::new(Book::default(), &b, cfg()),
            ),
        ])
        .unwrap();
        let mut order = Vec::new();
        let n = m
            .run(|mk, _, b| order.push((mk.coin.clone(), b.block.height)))
            .unwrap();
        assert_eq!(n, 3);
        assert_eq!(
            order,
            [
                ("SOL".into(), Some(1)),
                ("xyz:T".into(), Some(2)),
                ("SOL".into(), Some(3))
            ]
        );
        assert_eq!(m.order("SOL", 7).unwrap().1, Px(100));
        assert_eq!(m.order("xyz:T", 7).unwrap().1, Px(5));
        assert_eq!(m.order("xyz:T", 8), None);
        assert_eq!(m.order("BTC", 7), None);
        assert!(m.step().is_none());
    }

    #[test]
    fn blocks_of_one_time_go_in_height_order() {
        // Times cannot tell the two blocks apart; heights can. By time
        // alone the market listed first would go first.
        let a = [add(2, 1, 100)];
        let mut b = [add(1, 1, 200)];
        b[0].ts_ns = a[0].ts_ns;
        let parts = [("A", &a), ("B", &b)]
            .into_iter()
            .map(|(coin, events)| {
                (
                    Market::perp(coin, 2),
                    Replay::new(Book::default(), events, cfg()),
                )
            })
            .collect();
        let mut m = MultiReplay::new(parts).unwrap();
        let mut order = Vec::new();
        m.run(|_, _, b| order.push(b.block.height)).unwrap();
        assert_eq!(order, [Some(1), Some(2)]);
    }

    #[test]
    fn a_heightless_market_never_sees_a_future_book() {
        let node = [add(2, 1, 100), add(4, 2, 110)];
        let mut timed = [add(1, 3, 50), add(2, 4, 51), add(3, 5, 52)];
        for e in &mut timed {
            e.block = None;
        }
        let mut m = MultiReplay::new(vec![
            (
                Market::perp("SOL", 2),
                Replay::new(Book::default(), &node, cfg()),
            ),
            (
                Market::perp("BTC", 5),
                Replay::new(Book::default(), &timed, cfg()),
            ),
        ])
        .unwrap();
        let mut observed = Vec::new();
        while let Some(b) = m.step() {
            let b = b.unwrap();
            observed.push((b.block.ts_ns, b.market, m.book_at(0).best_bid()));
        }
        assert_eq!(
            observed,
            [
                (1_000, 1, None),
                (2_000, 0, Some(Px(100))),
                (2_000, 1, Some(Px(100))),
                (3_000, 1, Some(Px(100))),
                (4_000, 0, Some(Px(110))),
            ]
        );
    }

    #[test]
    fn a_later_missing_height_switches_the_whole_heap_to_time() {
        // Height wins first. After the switch both waiting markets need
        // fresh keys, including the one whose time was earlier.
        let mut a = [add(1, 1, 100), add(4, 2, 100)];
        a[1].block = None;
        let b = [add(2, 1, 200)];
        let mut c = [add(3, 1, 300)];
        c[0].ts_ns = 1_500;
        let parts = [("A", &a[..]), ("B", &b), ("C", &c)]
            .into_iter()
            .map(|(coin, events)| {
                (
                    Market::perp(coin, 2),
                    Replay::new(Book::default(), events, cfg()),
                )
            })
            .collect();
        let mut m = MultiReplay::new(parts).unwrap();
        let mut order = Vec::new();
        m.run(|_, _, b| order.push(b.market)).unwrap();
        assert_eq!(order, [0, 2, 1, 0]);
    }

    #[test]
    fn refuses_empty_and_duplicates() {
        assert_eq!(MultiReplay::new(vec![]).unwrap_err(), MultiError::Empty);
        let a: [Event; 0] = [];
        let err = MultiReplay::new(vec![
            (
                Market::perp("SOL", 2),
                Replay::new(Book::default(), &a, cfg()),
            ),
            (
                Market::perp("SOL", 2),
                Replay::new(Book::default(), &a, cfg()),
            ),
        ])
        .unwrap_err();
        assert_eq!(err, MultiError::Duplicate("SOL".into()));
    }

    #[test]
    fn an_error_names_its_market_and_ends_the_replay() {
        // A second add of oid 7 in the same market is a book error.
        let a = [add(1, 7, 100), add(2, 7, 100)];
        let mut m = MultiReplay::new(vec![(
            Market::perp("xyz:T", 3),
            Replay::new(Book::default(), &a, cfg()),
        )])
        .unwrap();
        assert!(m.step().unwrap().is_ok());
        let e = m.step().unwrap().unwrap_err();
        assert_eq!((e.market, e.coin.as_str()), (0, "xyz:T"));
        assert!(m.step().is_none());
    }

    #[test]
    fn audit_failed_market_cannot_truncate_healthy_replay() {
        let a = [add(1, 1, 100), add(3, 2, 101)];
        let b = [add(4, 3, 200)];
        let mut failed = Replay::new(Book::default(), &a, ReplayConfig::default());
        failed.step().unwrap().unwrap();
        assert!(matches!(failed.step(), Some(Err(ReplayError::Gap(_)))));
        let healthy = Replay::new(Book::default(), &b, cfg());
        assert!(
            MultiReplay::new(vec![
                (Market::perp("A", 2), failed),
                (Market::perp("B", 2), healthy),
            ])
            .is_err()
        );
    }
}
