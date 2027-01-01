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

use serde::{Deserialize, Serialize};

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
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Init {
    /// Bid levels, best (highest) first.
    pub bids: Levels,
    /// Ask levels, best (lowest) first.
    pub asks: Levels,
}

/// Block table, one entry per block.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blocks {
    /// Block time in ms after [`Clip::t0_ns`].
    pub t_ms: Vec<u32>,
    /// One past the block's last event, as an index into [`Events`].
    pub end: Vec<u32>,
}

/// Event columns, all the same length, in execution order.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
    /// Time of the first block, ns since the Unix epoch. This absolute
    /// timestamp is the only integer not bounded to JavaScript's safe range.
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
    /// Reusing an already failed replay returns a clip limit error, even
    /// if the requested interval has no blocks.
    /// Returns replay failures or [`ReplayError::ClipLimit`] for decreasing
    /// timestamps, block offsets or event indices beyond `u32`, or prices,
    /// deltas or level totals outside the browser's exact integer range.
    /// A limit detected while recording a block is returned after applying
    /// that block. A replay failure within it takes precedence. Earlier
    /// blocks are not rolled back.
    pub fn record(
        replay: &mut Replay<'_>,
        scale: Scale,
        coin: &str,
        source: &str,
        from_ns: u64,
        to_ns: u64,
    ) -> Result<Self, ReplayError> {
        // A failed replay may contain a partially applied block. An
        // empty clip would publish that state without stepping again.
        if replay.is_failed() {
            return Err(ReplayError::ClipLimit("replay already failed"));
        }
        let events = replay.events();
        // Skip to the first block at or after `from_ns`.
        while let Some(e) = events.get(replay.position()) {
            if e.ts_ns >= from_ns {
                break;
            }
            let block = replay
                .step()
                .ok_or(ReplayError::ClipLimit("replay already failed"))??;
            check_time(events, &block)?;
        }
        let book = replay.book();
        let px_base = mid_px(book).unwrap_or(0);
        let mut rec = Recorder {
            px_base,
            ev: Events::default(),
            error: None,
        };
        let mut blocks = Blocks::default();
        let mut first_ts = None;
        let init = Init {
            bids: try_levels(book, Side::Bid, px_base)?,
            asks: try_levels(book, Side::Ask, px_base)?,
        };
        while let Some(e) = events.get(replay.position()) {
            if e.ts_ns >= to_ns {
                break;
            }
            let b = replay
                .step_observed(&mut rec)
                .ok_or(ReplayError::ClipLimit("replay already failed"))??;
            if let Some(err) = rec.error.take() {
                return Err(err);
            }
            check_time(events, &b)?;
            let t0 = *first_ts.get_or_insert(b.ts_ns);
            let ms = (b.ts_ns - t0) / 1_000_000;
            blocks.t_ms.push(
                u32::try_from(ms)
                    .map_err(|_| ReplayError::ClipLimit("millisecond offset exceeds u32"))?,
            );
            blocks.end.push(event_end(rec.ev.kind.len())?);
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

fn check_time(events: &[Event], block: &Block) -> Result<(), ReplayError> {
    if block.start > 0 && events[block.start - 1].ts_ns > block.ts_ns {
        return Err(ReplayError::ClipLimit("block time went backwards"));
    }
    Ok(())
}

fn event_end(count: usize) -> Result<u32, ReplayError> {
    u32::try_from(count).map_err(|_| ReplayError::ClipLimit("event count exceeds u32"))
}

const MAX_SAFE: u64 = (1 << 53) - 1;

fn check_price(price: i64) -> Result<i64, ReplayError> {
    if price.unsigned_abs() > MAX_SAFE {
        return Err(ReplayError::ClipLimit(
            "price exceeds JavaScript safe integer range",
        ));
    }
    Ok(price)
}

fn offset(px: Px, base: i64) -> Result<i64, ReplayError> {
    // Both operands have already been bounded before the subtraction.
    check_price(check_price(px.0)? - base)
}

fn size(lots: u64) -> Result<i64, ReplayError> {
    if lots > MAX_SAFE {
        return Err(ReplayError::ClipLimit(
            "size exceeds JavaScript safe integer range",
        ));
    }
    Ok(i64::try_from(lots).expect("53 bits fit in i64"))
}

/// Levels of one side, best first, prices relative to `px_base`.
///
/// # Errors
///
/// Returns [`ReplayError::ClipLimit`] if the base, a price, a price
/// offset or a total is outside JavaScript's safe integer range.
pub fn try_levels(book: &Book, side: Side, px_base: i64) -> Result<Levels, ReplayError> {
    check_price(px_base)?;
    book.levels_best_first(side)
        .map(|(px, l)| Ok([offset(px, px_base)?, size(l.total)?, i64::from(l.count)]))
        .collect()
}

/// Levels of one side for trusted inputs. Prices are relative to `px_base`.
///
/// # Panics
///
/// If a level total or relative price cannot fit in `i64`. For browser
/// output, use [`try_levels`] to check the narrower safe integer range.
pub fn levels(book: &Book, side: Side, px_base: i64) -> Levels {
    book.levels_best_first(side)
        .map(|(px, l)| {
            [
                px.0.checked_sub(px_base).expect("relative price fits i64"),
                i64::try_from(l.total).expect("size fits i64"),
                i64::from(l.count),
            ]
        })
        .collect()
}

/// Midpoint rounded toward the bid, as in the original clip format.
fn mid_px(book: &Book) -> Option<i64> {
    let (Px(b), Px(a)) = (book.best_bid()?, book.best_ask()?);
    let mid = i128::from(b) + (i128::from(a) - i128::from(b)) / 2;
    Some(i64::try_from(mid).expect("midpoint between i64 prices"))
}

struct Recorder {
    px_base: i64,
    ev: Events,
    error: Option<ReplayError>,
}

impl Recorder {
    fn record_event(&mut self, book: &Book, e: &Event) -> Result<(), ReplayError> {
        let px = offset(e.px, self.px_base)?;
        let (kind, d) = match e.kind {
            EventKind::Add { sz, .. } => {
                let delta = size(sz.0)?;
                // Only adds can increase the total above the seed bound.
                let total = book.level(e.side, e.px).map_or(0, |l| l.total);
                size(total.saturating_add(sz.0))?;
                (Kind::Add, delta)
            }
            EventKind::Fill { before, after } | EventKind::Resize { before, after } => {
                let kind = if matches!(e.kind, EventKind::Fill { .. }) {
                    Kind::Fill
                } else {
                    Kind::Resize
                };
                let removed = before
                    .0
                    .checked_sub(after.0)
                    .ok_or(ReplayError::ClipLimit("negative reduction"))?;
                (kind, -size(removed)?)
            }
            EventKind::Remove { reason } => {
                let left = size(book.size_of(e.oid).map_or(0, |s| s.0))?;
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
        self.ev.px.push(px);
        self.ev.kind.push(kind as u8);
        self.ev.class.push(e.class as u8);
        self.ev.d.push(d);
        Ok(())
    }
}

impl Observer for Recorder {
    fn on_event(&mut self, book: &Book, e: &Event) {
        if self.error.is_none() {
            self.error = self.record_event(book, e).err();
        }
    }

    fn on_phase(&mut self, _: &Book, _: &Batch, _: Class) {}
    fn on_block_end(&mut self, _: &Book, _: &Block) {}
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

    fn record(book: Book, events: &[Event]) -> Result<Clip, ReplayError> {
        let cfg = ReplayConfig {
            fail_on_gap: false,
            ..ReplayConfig::default()
        };
        let mut replay = Replay::new(book, events, cfg);
        Clip::record(&mut replay, Scale::perp(5), "BTC", "test", 0, u64::MAX)
    }

    fn sized(seq: u64, lots: u64) -> Event {
        Event {
            kind: EventKind::Add {
                sz: Sz(lots),
                insert_before: None,
            },
            ..bid(seq, 0, 1)
        }
    }

    #[test]
    fn clip_clock_and_index_boundaries() {
        let last = u64::from(u32::MAX) * MS + MS - 1;
        let first = bid(0, 0, 1);
        let clip = record(Book::default(), &[first, bid(1, last, 1)]).unwrap();
        assert_eq!(clip.blocks.t_ms, [0, u32::MAX]);
        for events in [
            vec![first, bid(1, last + 1, 1)],
            vec![first, bid(1, 4, 1), bid(2, 3, 1)],
        ] {
            assert!(matches!(
                record(Book::default(), &events),
                Err(ReplayError::ClipLimit(_))
            ));
        }
        assert_eq!(event_end(u32::MAX as usize), Ok(u32::MAX));
        #[cfg(target_pointer_width = "64")]
        assert!(event_end(u32::MAX as usize + 1).is_err());
    }

    #[test]
    fn clip_sizes_are_safe_in_seed_deltas_and_running_totals() {
        let clip = record(Book::default(), &[sized(0, MAX_SAFE)]).unwrap();
        assert_eq!(clip.ev.d, [i64::try_from(MAX_SAFE).unwrap()]);
        for lots in [MAX_SAFE + 1, u64::MAX] {
            let mut book = Book::default();
            book.apply(&sized(0, lots)).unwrap();
            assert!(matches!(record(book, &[]), Err(ReplayError::ClipLimit(_))));
            assert!(matches!(
                record(Book::default(), &[sized(0, lots)]),
                Err(ReplayError::ClipLimit(_))
            ));
        }
        let events = [sized(0, MAX_SAFE), sized(1, 1), bid(2, 1, 2)];
        let mut replay = Replay::new(Book::default(), &events, ReplayConfig::default());
        let result = Clip::record(&mut replay, Scale::perp(5), "BTC", "test", 0, 2);
        assert!(matches!(result, Err(ReplayError::ClipLimit(_))));
        assert_eq!(replay.position(), 2);
    }

    #[test]
    fn clip_rejects_unsafe_absolute_and_relative_prices() {
        let max = i64::try_from(MAX_SAFE).unwrap();
        let mut book = Book::default();
        book.add(1, Side::Bid, Px(max), Sz(1), None).unwrap();
        assert_eq!(try_levels(&book, Side::Bid, 0).unwrap(), [[max, 1, 1]]);
        assert!(try_levels(&book, Side::Bid, -1).is_err());
        assert!(try_levels(&book, Side::Bid, max + 1).is_err());
        let ask = Event {
            side: Side::Ask,
            ..bid(2, 0, i64::MIN)
        };
        assert!(matches!(
            record(Book::default(), &[ask]),
            Err(ReplayError::ClipLimit(_))
        ));
        let mut book = Book::default();
        book.add(1, Side::Bid, Px(i64::MIN), Sz(1), None).unwrap();
        book.add(2, Side::Ask, Px(i64::MAX), Sz(1), None).unwrap();
        assert_eq!(mid_px(&book), Some(-1));
        assert!(matches!(record(book, &[]), Err(ReplayError::ClipLimit(_))));
    }

    #[test]
    fn malformed_fill_returns_book_error_before_clip_error() {
        let fill = Event {
            kind: EventKind::Fill {
                before: Sz(1),
                after: Sz(2),
            },
            class: Class::Taker,
            ..bid(0, 1, 1)
        };
        assert!(matches!(
            record(Book::default(), &[sized(0, 1), fill]),
            Err(ReplayError::Book { .. })
        ));
    }

    #[test]
    fn clip_deserialization_rejects_unknown_fields() {
        let clip = record(Book::default(), &[]).unwrap();
        for key in ["", "init", "blocks", "ev"] {
            let mut json = serde_json::to_value(&clip).unwrap();
            let part = if key.is_empty() {
                &mut json
            } else {
                &mut json[key]
            };
            part["unknown"] = true.into();
            assert!(serde_json::from_value::<Clip>(json).is_err());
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
