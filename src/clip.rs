//! A compact, precomputed replay clip for the browser viewer (`viewer/`).
//!
//! A [`Clip`] holds the book's price levels at the start of a time window and
//! then every event of every block in the window, reduced to what a depth
//! ladder needs: side, price, how the level's total size and order count
//! change, what kind of change it is, and the sort class it ran in. The viewer
//! rebuilds the levels from these deltas in the browser, so the clip carries
//! no order ids and no user data.
//!
//! The clip is written as JSON with one array per column, which keeps it
//! small and needs no parser beyond `JSON.parse`. `tests/viewer_clip.rs`
//! decodes the written JSON on its own and checks that every level matches
//! the engine's book after every block.

use serde::Serialize;

use crate::book::Book;
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::num::{Px, Scale};
use crate::replay::{Batch, Block, Observer, Replay, ReplayError};

/// Version of the clip layout. The viewer refuses any other.
pub const FORMAT: u32 = 1;

/// What an event did to its price level, as written in [`Events::kind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// An order came to rest: count +1, size +sz.
    Add = 0,
    /// A trade against a resting order that stays on the book.
    Fill = 1,
    /// A size cut that is not a trade (a reduce-only clip).
    Resize = 2,
    /// The owner canceled the order: count -1.
    Cancel = 3,
    /// The exchange canceled the order: count -1.
    SystemCancel = 4,
    /// The order's last size traded: count -1.
    FillRemove = 5,
    /// The order left for a reason the data does not give: count -1.
    Remove = 6,
}

impl Kind {
    /// Change in the level's order count.
    pub fn count_delta(self) -> i32 {
        match self {
            Self::Add => 1,
            Self::Fill | Self::Resize => 0,
            Self::Cancel | Self::SystemCancel | Self::FillRemove | Self::Remove => -1,
        }
    }
}

/// Price levels of one side, best first: `[price, total size, order count]`
/// with price relative to [`Clip::px_base`].
pub type Levels = Vec<[i64; 3]>;

/// The book at the start of the clip.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Init {
    /// Bid levels, best (highest) first.
    pub bids: Levels,
    /// Ask levels, best (lowest) first.
    pub asks: Levels,
}

/// Block table, one entry per block.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Blocks {
    /// Block time in ms after [`Clip::t0_ns`].
    pub t_ms: Vec<u32>,
    /// One past the block's last event, as an index into [`Events`].
    pub end: Vec<u32>,
}

/// Event columns, all the same length, in execution order.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Events {
    /// 0 for bid, 1 for ask.
    pub side: Vec<u8>,
    /// Price relative to [`Clip::px_base`], in ticks of the price scale.
    pub px: Vec<i64>,
    /// [`Kind`] as a number.
    pub kind: Vec<u8>,
    /// [`Class`] as a number: 0 exchange-run, 1 post-only, 2 cancel, 3 taker.
    pub class: Vec<u8>,
    /// Change in the level's total size, in lots of the size scale.
    pub d: Vec<i64>,
}

/// A precomputed clip of a replay. See the module docs.
#[derive(Clone, Debug, Serialize)]
pub struct Clip {
    /// Layout version, [`FORMAT`].
    pub format: u32,
    /// Coin.
    pub coin: String,
    /// Decimal places of a price.
    pub px_decimals: u32,
    /// Decimal places of a size.
    pub sz_decimals: u32,
    /// Where the data comes from, shown by the viewer.
    pub source: String,
    /// Time of the first block, ns since the Unix epoch.
    pub t0_ns: u64,
    /// Added to every price in the clip.
    pub px_base: i64,
    /// Levels before the first block.
    pub init: Init,
    /// Blocks.
    pub blocks: Blocks,
    /// Events.
    pub ev: Events,
}

impl Clip {
    /// Record the blocks of `replay` whose time is in `[from_ns, to_ns)`.
    ///
    /// Blocks before `from_ns` are applied without recording; the replay
    /// stops after the last block before `to_ns`, so the caller can keep
    /// stepping it. The replay must already be reconciled: this function
    /// trusts its input.
    ///
    /// # Errors
    ///
    /// The first [`ReplayError`] of the replay.
    pub fn record(
        replay: &mut Replay<'_>,
        scale: Scale,
        coin: &str,
        source: &str,
        from_ns: u64,
        to_ns: u64,
    ) -> Result<Self, ReplayError> {
        let events = replay.events();
        // Skip to the first block at or after `from_ns`.
        while let Some(e) = events.get(next_pos(replay)) {
            if e.ts_ns >= from_ns {
                break;
            }
            if let Some(r) = replay.step() {
                r?;
            }
        }
        let book = replay.book();
        let px_base = mid_px(book).unwrap_or(0);
        let mut rec = Recorder {
            px_base,
            ev: Events::default(),
        };
        let mut blocks = Blocks::default();
        let mut first_ts = None;
        let init = Init {
            bids: levels(book, Side::Bid, px_base),
            asks: levels(book, Side::Ask, px_base),
        };
        while let Some(e) = events.get(next_pos(replay)) {
            if e.ts_ns >= to_ns {
                break;
            }
            let Some(r) = replay.step_observed(&mut rec) else {
                break;
            };
            let b = r?;
            let t0 = *first_ts.get_or_insert(b.ts_ns);
            blocks
                .t_ms
                .push(u32::try_from((b.ts_ns - t0) / 1_000_000).expect("clip under 49 days"));
            blocks
                .end
                .push(u32::try_from(rec.ev.kind.len()).expect("clip under 4 G events"));
        }
        Ok(Self {
            format: FORMAT,
            coin: coin.to_owned(),
            px_decimals: scale.px_decimals,
            sz_decimals: scale.sz_decimals,
            source: source.to_owned(),
            t0_ns: first_ts.unwrap_or(from_ns),
            px_base,
            init,
            blocks,
            ev: rec.ev,
        })
    }

    /// Number of events in the clip.
    pub fn len(&self) -> usize {
        self.ev.kind.len()
    }

    /// True if the clip holds no event.
    pub fn is_empty(&self) -> bool {
        self.ev.kind.is_empty()
    }

    /// The clip as JSON.
    ///
    /// # Errors
    ///
    /// Never in practice: every field serializes.
    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string(self)
    }
}

/// Index of the next event the replay will apply.
fn next_pos(replay: &Replay<'_>) -> usize {
    replay.position()
}

/// Levels of one side, best first, prices relative to `px_base`.
pub fn levels(book: &Book, side: Side, px_base: i64) -> Levels {
    book.levels_best_first(side)
        .map(|(px, l)| {
            [
                px.0 - px_base,
                i64::try_from(l.total).expect("size fits i64"),
                i64::from(l.count),
            ]
        })
        .collect()
}

/// Midpoint of the best bid and ask, rounded down to a tick.
fn mid_px(book: &Book) -> Option<i64> {
    let (Px(b), Px(a)) = (book.best_bid()?, book.best_ask()?);
    Some(b + (a - b) / 2)
}

struct Recorder {
    px_base: i64,
    ev: Events,
}

impl Observer for Recorder {
    fn on_event(&mut self, book: &Book, e: &Event) {
        let (kind, d) = match e.kind {
            EventKind::Add { sz, .. } => (Kind::Add, i64::try_from(sz.0).expect("size fits i64")),
            EventKind::Fill { before, after } => (Kind::Fill, -signed(before.0 - after.0)),
            EventKind::Resize { before, after } => (Kind::Resize, -signed(before.0 - after.0)),
            EventKind::Remove { reason } => {
                let left = book.size_of(e.oid).map_or(0, |s| signed(s.0));
                let kind = match reason {
                    RemoveReason::Fill => Kind::FillRemove,
                    RemoveReason::Cancel => Kind::Cancel,
                    RemoveReason::SystemCancel(_) => Kind::SystemCancel,
                    RemoveReason::Unknown => Kind::Remove,
                };
                (kind, -left)
            }
        };
        self.ev.side.push(match e.side {
            Side::Bid => 0,
            Side::Ask => 1,
        });
        self.ev.px.push(e.px.0 - self.px_base);
        self.ev.kind.push(kind as u8);
        self.ev.class.push(e.class as u8);
        self.ev.d.push(d);
    }

    fn on_phase(&mut self, _: &Book, _: &Batch, _: Class) {}
    fn on_block_end(&mut self, _: &Book, _: &Block) {}
}

fn signed(v: u64) -> i64 {
    i64::try_from(v).expect("size fits i64")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::num::Sz;
    use crate::replay::ReplayConfig;

    const MS: u64 = 1_000_000;

    /// A post-only bid of one lot, alone in the block at `ts`.
    fn bid(seq: u64, ts: u64, px: i64) -> Event {
        Event {
            ts_ns: ts,
            block: None,
            seq,
            oid: seq,
            side: Side::Bid,
            px: Px(px),
            kind: EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
            class: Class::Maker,
        }
    }

    #[test]
    fn a_clip_holds_the_blocks_of_its_window_and_stops_there() {
        let events = [
            bid(0, 10 * MS, 100),
            bid(1, 20 * MS, 101),
            bid(2, 30 * MS, 102),
            bid(3, 40 * MS, 103),
            bid(4, 50 * MS, 104),
        ];
        // The clip of a window, and where it leaves the replay.
        let record = |from: u64, to: u64| {
            let mut r = Replay::new(Book::default(), &events, ReplayConfig::default());
            let clip = Clip::record(&mut r, Scale::perp(5), "BTC", "test", from, to).unwrap();
            (clip, r.position())
        };

        // From the first block up to, and without, the block at 40 ms.
        let (clip, next) = record(10 * MS, 40 * MS);
        assert_eq!((clip.len(), next), (3, 3));
        assert!(clip.init.bids.is_empty() && clip.init.asks.is_empty());
        assert_eq!((clip.t0_ns, clip.px_base), (10 * MS, 0));
        assert_eq!(clip.blocks.t_ms, [0, 10, 20]);
        assert_eq!(clip.blocks.end, [1, 2, 3]);
        assert_eq!(clip.ev.px, [100, 101, 102]);

        // Blocks before the window are applied and show as the first levels.
        let (clip, next) = record(25 * MS, 45 * MS);
        assert_eq!((clip.len(), next), (2, 4));
        assert_eq!(clip.init.bids, [[101, 1, 1], [100, 1, 1]]);
        assert_eq!(clip.t0_ns, 30 * MS);
        assert_eq!(clip.blocks.t_ms, [0, 10]);
        assert_eq!(clip.ev.px, [102, 103]);

        // A window after the last block applies everything and records nothing.
        let (clip, next) = record(60 * MS, 70 * MS);
        assert!(clip.is_empty());
        assert_eq!((clip.len(), next, clip.t0_ns), (0, 5, 60 * MS));
        assert_eq!(clip.init.bids.len(), 5);
    }
}
