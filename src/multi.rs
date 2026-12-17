//! Several markets in one replay (ROADMAP.md M30).
//!
//! Order ids are not unique across coins: the same oid can rest in two
//! books. So a multi-market replay is one [`Replay`] per market, each with
//! its own [`Book`], and an order is found by `(coin, oid)`. Hyperliquid
//! matches each coin's book on its own, so replaying them one block at a
//! time in height order gives every book exactly the states a one-coin
//! replay gives; [`MultiReplay`] adds the ordering, never a cross-coin
//! effect.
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
}

impl fmt::Display for MultiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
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

/// Order key in the heap: block height (`u64::MAX` when the source has
/// none, so time decides), block time, market index.
type Key = Reverse<(u64, u64, usize)>;

/// One replay per market, stepped together in block order.
#[derive(Debug)]
pub struct MultiReplay<'a> {
    markets: Vec<Market>,
    replays: Vec<Replay<'a>>,
    by_coin: FxHashMap<String, usize>,
    heap: BinaryHeap<Key>,
    failed: bool,
}

impl<'a> MultiReplay<'a> {
    /// Replay `parts`, one `(market, replay)` per coin.
    ///
    /// # Errors
    ///
    /// Returns [`MultiError`] if `parts` is empty or names a coin twice.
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
            markets.push(m);
            replays.push(r);
        }
        let mut heap = BinaryHeap::with_capacity(replays.len());
        for (i, r) in replays.iter().enumerate() {
            if let Some(k) = key(r, i) {
                heap.push(k);
            }
        }
        Ok(Self {
            markets,
            replays,
            by_coin,
            heap,
            failed: false,
        })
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
    /// height, then lowest block time, then the market given first. `None`
    /// when every market is done.
    ///
    /// An error ends the replay: every call after the first `Some(Err(_))`
    /// returns `None`.
    pub fn step(&mut self) -> Option<Result<MarketBlock, MarketError>> {
        if self.failed {
            return None;
        }
        let Reverse((_, _, i)) = self.heap.pop()?;
        let r = &mut self.replays[i];
        match r.step()? {
            Ok(block) => {
                if let Some(k) = key(r, i) {
                    self.heap.push(k);
                }
                Some(Ok(MarketBlock { market: i, block }))
            }
            Err(error) => {
                self.failed = true;
                Some(Err(MarketError {
                    market: i,
                    coin: self.markets[i].coin.clone(),
                    error,
                }))
            }
        }
    }

    /// Run to the end, calling `on_block` with the market, its book and the
    /// block after each block. Returns the number of blocks applied.
    ///
    /// # Errors
    ///
    /// Returns the first [`MarketError`].
    pub fn run(
        &mut self,
        mut on_block: impl FnMut(&Market, &Book, &MarketBlock),
    ) -> Result<u64, MarketError> {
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

fn key(r: &Replay<'_>, i: usize) -> Option<Key> {
    let e = r.events().get(r.position())?;
    Some(Reverse((e.block.unwrap_or(u64::MAX), e.ts_ns, i)))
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
}
