//! Deterministic replay driver: blocks, batches and gap detection
//! (DESIGN.md section 7, decision D3).
//!
//! The unit of time is the **block**: every event of the coin that carries
//! one block time. Nothing outside the chain acts between two events of a
//! block, so a replay stops only between blocks, and latency is counted in
//! blocks.
//!
//! Inside a block Hyperliquid sorts the actions of each consensus batch
//! (see [`Class`]) and the data lists events in execution order. A **batch**
//! here is a maximal run of a block's events whose class never decreases:
//! lead events, then makers, then cancels, then takers. On Oxford data
//! almost every block is one batch; on node data without order statuses
//! about a quarter are several. A block with more holds either several consensus batches
//! or an action the join does not recognize; the data cannot say which
//! (DESIGN.md D3). The phase boundaries are exposed so the simulator can
//! place hypothetical orders in the right phase.
//!
//! The driver allocates nothing per event or per block. A gap (time going
//! backwards, a time jump beyond the configured limit, or missing or
//! reversed block heights) is either a hard error or recorded, never skipped
//! silently.

use std::fmt;
use std::ops::Range;

use crate::book::{Book, BookError};
use crate::event::{Class, Event, Side};

/// One block of events, as an index range into the event slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    /// Zero-based count of the blocks that touch this coin. A block with no
    /// event for the coin is not in the data, so this is not a block height.
    pub index: u64,
    /// Block time of every event in the block.
    pub ts_ns: u64,
    /// Block height, if the source has one.
    pub height: Option<u64>,
    /// First event.
    pub start: usize,
    /// One past the last event.
    pub end: usize,
    /// Number of batches (see [`Batch`]): 1 for almost every Oxford block.
    pub batches: u32,
}

impl Block {
    /// The block's batches, in order.
    pub fn iter_batches<'e>(&self, events: &'e [Event]) -> impl Iterator<Item = Batch> + 'e {
        let (block, end) = (self.index, self.end);
        let mut at = self.start;
        (0u32..).map_while(move |nth| {
            let b = next_batch(&events[..end], at, block, nth)?;
            at = b.end;
            Some(b)
        })
    }
}

/// One batch of a block, as index ranges into the event slice: a run of
/// events in Hyperliquid's sorted order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Batch {
    /// Index of the block the batch belongs to ([`Block::index`]).
    pub block: u64,
    /// Position of the batch inside its block, from 0.
    pub nth: u32,
    /// Block time of every event in the batch.
    pub ts_ns: u64,
    /// First event.
    pub start: usize,
    /// End of the lead events (first event of a sorted action).
    pub lead_end: usize,
    /// End of the maker phase (first cancel or taker event).
    pub maker_end: usize,
    /// End of the cancel phase (first taker event).
    pub cancel_end: usize,
    /// One past the last event.
    pub end: usize,
    /// True for the last batch of its block.
    pub last: bool,
}

impl Batch {
    /// Event range of one phase.
    pub fn phase(&self, class: Class) -> Range<usize> {
        match class {
            Class::Lead => self.start..self.lead_end,
            Class::Maker => self.lead_end..self.maker_end,
            Class::Cancel => self.maker_end..self.cancel_end,
            Class::Taker => self.cancel_end..self.end,
        }
    }
}

/// Extent of the block starting at `start`, without applying it.
pub fn next_block(events: &[Event], start: usize, index: u64) -> Option<Block> {
    let first = events.get(start)?;
    let (mut end, mut batches, mut prev) = (start, 1, Class::Lead);
    for e in &events[start..] {
        if e.ts_ns != first.ts_ns || e.block != first.block {
            break;
        }
        batches += u32::from(e.class < prev);
        prev = e.class;
        end += 1;
    }
    Some(Block {
        index,
        ts_ns: first.ts_ns,
        height: first.block,
        start,
        end,
        batches,
    })
}

/// Split point of the batch starting at `start`, without applying it. The
/// batch ends where the block does or where the class drops. `block` and
/// `nth` are copied into the result.
pub fn next_batch(events: &[Event], start: usize, block: u64, nth: u32) -> Option<Batch> {
    let first = events.get(start)?;
    let same_block = |e: &Event| e.ts_ns == first.ts_ns && e.block == first.block;
    let mut counts = [0usize; 4];
    let mut prev = Class::Lead;
    for e in &events[start..] {
        if !same_block(e) || e.class < prev {
            break;
        }
        counts[e.class as usize] += 1;
        prev = e.class;
    }
    let lead_end = start + counts[Class::Lead as usize];
    let maker_end = lead_end + counts[Class::Maker as usize];
    let cancel_end = maker_end + counts[Class::Cancel as usize];
    let end = cancel_end + counts[Class::Taker as usize];
    Some(Batch {
        block,
        nth,
        ts_ns: first.ts_ns,
        start,
        lead_end,
        maker_end,
        cancel_end,
        end,
        last: !events.get(end).is_some_and(same_block),
    })
}

/// Hooks into a replay, for code that reacts to the book between events
/// (the simulator and the cancel-first study). All methods default to doing
/// nothing.
pub trait Observer {
    /// A phase of `batch` is about to start; `book` is the state before its
    /// first event. Called for every phase of every batch, in
    /// [`Class::ORDER`], even when the phase is empty.
    fn on_phase(&mut self, _book: &Book, _batch: &Batch, _phase: Class) {}
    /// `event` is about to be applied to `book`.
    fn on_event(&mut self, _book: &Book, _event: &Event) {}
    /// `batch` is fully applied.
    fn on_batch_end(&mut self, _book: &Book, _batch: &Batch) {}
    /// `block` is fully applied.
    fn on_block_end(&mut self, _book: &Book, _block: &Block) {}
}

impl Observer for () {}

/// A discontinuity in the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    /// Time went backwards between blocks, or, on data without heights, a
    /// resumed replay's events continue the block the replay before it
    /// ended with (equal times).
    TimeReversal {
        /// First event of the later block.
        seq: u64,
        /// Previous block time.
        prev_ts: u64,
        /// This block time.
        ts: u64,
    },
    /// Time jumped forward by more than `ReplayConfig::max_time_gap_ns`.
    TimeJump {
        /// First event of the later block.
        seq: u64,
        /// Previous block time.
        prev_ts: u64,
        /// This block time.
        ts: u64,
    },
    /// Block heights skipped.
    MissingBlocks {
        /// First event of the later block.
        seq: u64,
        /// Previous height.
        prev: u64,
        /// This height.
        next: u64,
    },
    /// Block height went backwards, or a resumed replay's events continue
    /// the block the replay before it ended with (equal heights).
    BlockReversal {
        /// First event of the later block.
        seq: u64,
        /// Previous height.
        prev: u64,
        /// This height.
        next: u64,
    },
}

impl fmt::Display for Gap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::TimeReversal { seq, prev_ts, ts } => {
                write!(f, "event {seq}: time went back from {prev_ts} to {ts}")
            }
            Self::TimeJump { seq, prev_ts, ts } => {
                write!(
                    f,
                    "event {seq}: time jumped {} ms (from {prev_ts} to {ts})",
                    (ts - prev_ts) / 1_000_000
                )
            }
            Self::MissingBlocks { seq, prev, next } => write!(
                f,
                "event {seq}: blocks {} to {} missing",
                prev + 1,
                next - 1
            ),
            Self::BlockReversal { seq, prev, next } => {
                write!(f, "event {seq}: block went back from {prev} to {next}")
            }
        }
    }
}

/// Replay failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayError {
    /// A recorded clip cannot represent this replay.
    ClipLimit(&'static str),
    /// Invalid queue-value sampling schedule, rejected before replay.
    InvalidSchedule(&'static str),
    /// A gap with `fail_on_gap` set.
    Gap(Gap),
    /// The book rejected an event.
    Book {
        /// Event index.
        seq: u64,
        /// Error.
        err: BookError,
    },
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ClipLimit(reason) => write!(f, "clip limit: {reason}"),
            Self::InvalidSchedule(reason) => write!(f, "invalid sampling schedule: {reason}"),
            Self::Gap(g) => write!(f, "gap: {g}"),
            Self::Book { seq, err } => write!(f, "event {seq}: {err}"),
        }
    }
}

impl std::error::Error for ReplayError {}

/// Replay settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayConfig {
    /// Largest allowed forward time step between blocks.
    pub max_time_gap_ns: u64,
    /// Fail on the first gap (default) instead of recording it.
    pub fail_on_gap: bool,
    /// Treat skipped block heights as a gap (default). Node data holds an
    /// event only for blocks that touch the coin; its reader has already
    /// checked that the files hold every block, so
    /// [`crate::node::verified_replay`] turns this off.
    pub check_heights: bool,
}

impl Default for ReplayConfig {
    fn default() -> Self {
        Self {
            max_time_gap_ns: 10_000_000_000,
            fail_on_gap: true,
            check_heights: true,
        }
    }
}

/// A finished [`Replay`] between two windows of events
/// ([`Replay::suspend`], [`Replay::resume`]). It owns the book, so the
/// events of the window before can be dropped.
#[derive(Clone, Debug)]
pub struct ReplayCarry {
    book: Book,
    next_index: u64,
    prev: Option<(u64, Option<u64>)>,
    saw_heightless: bool,
    cfg: ReplayConfig,
    gaps: Vec<Gap>,
}

impl ReplayCarry {
    /// The book after the last block.
    #[must_use]
    pub fn book(&self) -> &Book {
        &self.book
    }

    /// Height of the last block applied, if any.
    #[must_use]
    pub fn last_height(&self) -> Option<u64> {
        self.prev.and_then(|(_, h)| h)
    }
}

/// Replay state over a slice of events.
#[derive(Clone, Debug)]
pub struct Replay<'a> {
    book: Book,
    events: &'a [Event],
    pos: usize,
    next_index: u64,
    prev: Option<(u64, Option<u64>)>,
    saw_heightless: bool,
    cfg: ReplayConfig,
    gaps: Vec<Gap>,
    failure: Option<Box<ReplayError>>,
}

impl<'a> Replay<'a> {
    /// Start a replay from a (seeded) book.
    pub fn new(book: Book, events: &'a [Event], cfg: ReplayConfig) -> Self {
        Self {
            book,
            events,
            pos: 0,
            next_index: 0,
            prev: None,
            saw_heightless: false,
            cfg,
            gaps: Vec::new(),
            failure: None,
        }
    }

    /// The settings this replay runs with.
    #[must_use]
    pub fn config(&self) -> ReplayConfig {
        self.cfg
    }

    /// The book after the last applied block.
    pub fn book(&self) -> &Book {
        &self.book
    }

    /// Recorded gaps (only when `fail_on_gap` is false).
    pub fn gaps(&self) -> &[Gap] {
        &self.gaps
    }

    /// Consume the replay, returning the book.
    pub fn into_book(self) -> Book {
        self.book
    }

    /// Hand a finished replay on to the next window's events: the book,
    /// the block count and the last block, so that [`Self::resume`] on the
    /// next window's events replays exactly what one replay over both
    /// windows' events would. `None` while events are left or after an
    /// error.
    #[must_use]
    pub fn suspend(self) -> Option<ReplayCarry> {
        (!self.is_failed() && self.pos == self.events.len()).then_some(ReplayCarry {
            book: self.book,
            next_index: self.next_index,
            prev: self.prev,
            saw_heightless: self.saw_heightless,
            cfg: self.cfg,
            gaps: self.gaps,
        })
    }

    /// Continue a suspended replay over the events that follow it. The
    /// windows must meet between two blocks: events that continue the last
    /// block applied (the same time and height) are reported as a gap ([`Gap::BlockReversal`],
    /// [`Gap::TimeReversal`]), because that block has already ended and
    /// hypothetical actions due in it have run.
    #[must_use]
    pub fn resume(carry: ReplayCarry, events: &'a [Event]) -> Self {
        Self {
            book: carry.book,
            events,
            pos: 0,
            next_index: carry.next_index,
            prev: carry.prev,
            saw_heightless: carry.saw_heightless,
            cfg: carry.cfg,
            gaps: carry.gaps,
            failure: None,
        }
    }

    pub(crate) fn saw_heightless(&self) -> bool {
        self.saw_heightless
    }

    /// The time of the last completed block, even just after resuming.
    pub(crate) fn last_time_ns(&self) -> Option<u64> {
        self.prev.map(|(ts, _)| ts)
    }

    /// Number of blocks applied so far (the index of the next block).
    pub fn blocks_done(&self) -> u64 {
        self.next_index
    }

    /// The events being replayed.
    pub fn events(&self) -> &'a [Event] {
        self.events
    }

    pub(crate) fn is_failed(&self) -> bool {
        self.failure.is_some()
    }

    /// Consumers that run until step returns None must distinguish
    /// exhaustion from an error returned by an earlier caller.
    pub(crate) fn check_failure(&self) -> Result<(), ReplayError> {
        if let Some(err) = self.failure.as_deref() {
            return Err(err.clone());
        }
        Ok(())
    }

    /// Whether the replay failed or still has events to apply.
    #[must_use]
    pub fn failed_or_left(&self) -> bool {
        self.is_failed() || self.pos < self.events.len()
    }

    /// Index of the next event to apply: the first event of the next block.
    pub fn position(&self) -> usize {
        self.pos
    }

    /// Apply the next block. `None` at the end of input.
    ///
    /// An error ends the replay: the book may hold a half-applied block, so
    /// every call after the first `Some(Err(_))` returns `None`.
    pub fn step(&mut self) -> Option<Result<Block, ReplayError>> {
        self.step_observed(&mut ())
    }

    /// Apply the next block, reporting each batch, each phase start and each
    /// event to `obs` before it is applied. Ends after an error, as
    /// [`step`](Self::step) does.
    pub fn step_observed<O: Observer + ?Sized>(
        &mut self,
        obs: &mut O,
    ) -> Option<Result<Block, ReplayError>> {
        if self.is_failed() {
            return None;
        }
        let out = self.apply_block(obs);
        if let Some(Err(err)) = &out {
            self.failure = Some(Box::new(err.clone()));
        }
        out
    }

    fn apply_block<O: Observer + ?Sized>(
        &mut self,
        obs: &mut O,
    ) -> Option<Result<Block, ReplayError>> {
        let first = *self.events.get(self.pos)?;
        if let Some(gap) = self.gap(first.seq, first.ts_ns, first.block) {
            if self.cfg.fail_on_gap {
                return Some(Err(ReplayError::Gap(gap)));
            }
            self.gaps.push(gap);
        }
        let (mut at, mut nth) = (self.pos, 0);
        while let Some(b) = next_batch(self.events, at, self.next_index, nth) {
            for phase in Class::ORDER {
                obs.on_phase(&self.book, &b, phase);
                for e in &self.events[b.phase(phase)] {
                    obs.on_event(&self.book, e);
                    if let Err(err) = self.book.apply(e) {
                        return Some(Err(ReplayError::Book { seq: e.seq, err }));
                    }
                }
            }
            obs.on_batch_end(&self.book, &b);
            at = b.end;
            nth += 1;
            // next_batch already checked the boundary. Asking it again
            // would scan the next block's first batch twice.
            if b.last {
                break;
            }
        }
        let block = Block {
            index: self.next_index,
            ts_ns: first.ts_ns,
            height: first.block,
            start: self.pos,
            end: at,
            batches: nth,
        };
        obs.on_block_end(&self.book, &block);
        self.saw_heightless |= block.height.is_none();
        self.prev = Some((block.ts_ns, block.height));
        self.pos = at;
        self.next_index += 1;
        Some(Ok(block))
    }

    /// Apply all blocks, calling `on_block` after each one. Returns the
    /// number of blocks applied.
    ///
    /// # Errors
    ///
    /// Returns the first [`ReplayError`]: a gap when `fail_on_gap` is set, or an event
    /// the book rejects. A replay that already failed returns that same error.
    pub fn run(&mut self, mut on_block: impl FnMut(&Book, &Block)) -> Result<u64, ReplayError> {
        self.check_failure()?;
        while let Some(b) = self.step() {
            let b = b?;
            on_block(&self.book, &b);
        }
        Ok(self.next_index)
    }

    fn gap(&self, seq: u64, ts: u64, block: Option<u64>) -> Option<Gap> {
        let (prev_ts, prev_block) = self.prev?;
        if let (Some(prev), Some(next)) = (prev_block, block) {
            // The same time and height as the block before can only follow
            // a resume cut inside that block: one replay never ends a block
            // before its last event.
            if next < prev || (next == prev && ts == prev_ts) {
                return Some(Gap::BlockReversal { seq, prev, next });
            }
            if self.cfg.check_heights && next - prev > 1 {
                return Some(Gap::MissingBlocks { seq, prev, next });
            }
        }
        // Without heights, the same time is the same cut inside a block.
        let same_block = ts == prev_ts && prev_block.is_none() && block.is_none();
        if ts < prev_ts || same_block {
            return Some(Gap::TimeReversal { seq, prev_ts, ts });
        }
        // Node data: heights were checked when the files were read, and
        // the time between blocks that touch a coin can be long.
        if self.cfg.check_heights && ts - prev_ts > self.cfg.max_time_gap_ns {
            return Some(Gap::TimeJump { seq, prev_ts, ts });
        }
        None
    }
}

/// 64-bit FNV-1a over the replay's observable output, for determinism checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Digest(pub u64);

impl Default for Digest {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Digest {
    /// Mix one value.
    pub fn write(&mut self, v: u64) {
        for b in v.to_le_bytes() {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }

    /// Mix a block and the book state after it: the block's bounds, the
    /// phase bounds of each of its batches, and size and count of the top
    /// `depth` levels per side. `events` is the slice being replayed.
    pub fn write_block(&mut self, book: &Book, events: &[Event], block: &Block, depth: usize) {
        for v in [
            block.index,
            block.ts_ns,
            block.height.unwrap_or(u64::MAX),
            block.start as u64,
            block.end as u64,
            u64::from(block.batches),
            book.len() as u64,
        ] {
            self.write(v);
        }
        for b in block.iter_batches(events) {
            for v in [b.lead_end, b.maker_end, b.cancel_end, b.end] {
                self.write(v as u64);
            }
        }
        for side in [Side::Bid, Side::Ask] {
            for (px, l) in book.levels_best_first(side).take(depth) {
                self.write(u64::from_le_bytes(px.0.to_le_bytes()));
                self.write(l.total);
                self.write(u64::from(l.count));
            }
            self.write(u64::MAX);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{EventKind, RemoveReason};
    use crate::num::{Px, Sz};

    fn ev(seq: u64, ts: u64, block: Option<u64>, class: Class, kind: EventKind) -> Event {
        Event {
            ts_ns: ts,
            block,
            seq,
            oid: seq,
            side: Side::Bid,
            px: Px(100),
            kind,
            class,
        }
    }

    fn add(seq: u64, ts: u64, class: Class) -> Event {
        ev(
            seq,
            ts,
            None,
            class,
            EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
        )
    }

    fn fill(seq: u64, ts: u64, class: Class) -> Event {
        let kind = EventKind::Fill {
            before: Sz(1),
            after: Sz(0),
        };
        ev(seq, ts, None, class, kind)
    }

    #[test]
    fn blocks_split_on_time_and_batches_on_class_drop() {
        let cancel = EventKind::Remove {
            reason: RemoveReason::Cancel,
        };
        let v = [
            fill(0, 10, Class::Lead),
            add(1, 10, Class::Maker),
            add(2, 10, Class::Maker),
            ev(3, 10, None, Class::Cancel, cancel),
            add(4, 10, Class::Taker),
            add(5, 10, Class::Maker), // class drops: second batch, same block
            add(6, 20, Class::Taker), // new time: new block
        ];
        let b0 = next_block(&v, 0, 0).unwrap();
        assert_eq!((b0.start, b0.end, b0.ts_ns, b0.batches), (0, 6, 10, 2));
        let batches: Vec<_> = b0.iter_batches(&v).collect();
        assert_eq!(batches.len(), 2);
        let b = batches[0];
        assert_eq!((b.block, b.nth, b.ts_ns), (0, 0, 10));
        assert_eq!(
            (b.start, b.lead_end, b.maker_end, b.cancel_end, b.end),
            (0, 1, 3, 4, 5)
        );
        assert_eq!(b.phase(Class::Maker), 1..3);
        assert!(!b.last);
        let b = batches[1];
        assert_eq!((b.block, b.nth, b.last), (0, 1, true));
        assert_eq!(
            (b.start, b.lead_end, b.maker_end, b.cancel_end, b.end),
            (5, 5, 6, 6, 6)
        );
        let b1 = next_block(&v, b0.end, 1).unwrap();
        assert_eq!((b1.start, b1.end, b1.ts_ns, b1.batches), (6, 7, 20, 1));
        assert!(next_block(&v, b1.end, 2).is_none());
    }

    #[test]
    fn a_step_is_a_whole_block() {
        // Three events at one time with a class drop between them: one
        // step, however many batches.
        let v = [
            add(0, 10, Class::Taker),
            add(1, 10, Class::Maker),
            add(2, 10, Class::Maker),
            add(3, 20, Class::Maker),
        ];
        let mut r = Replay::new(Book::default(), &v, ReplayConfig::default());
        assert_eq!(r.position(), 0);
        let b = r.step().unwrap().unwrap();
        assert_eq!(
            (b.index, b.ts_ns, b.start, b.end, b.batches),
            (0, 10, 0, 3, 2)
        );
        assert_eq!((r.book().len(), r.blocks_done()), (3, 1));
        // The next event to apply is the first of the next block.
        assert_eq!(r.position(), 3);
        let b = r.step().unwrap().unwrap();
        assert_eq!(
            (b.index, b.ts_ns, b.start, b.end, b.batches),
            (1, 20, 3, 4, 1)
        );
        assert!(r.step().is_none());
        assert_eq!(r.position(), 4);
        // The replay hands back the slice it was given, whole, and then
        // the book as the last block left it.
        assert_eq!(r.events(), &v[..]);
        assert_eq!(r.into_book().len(), 4);
    }

    #[test]
    fn maximum_height_does_not_wrap() {
        let mut replay = Replay::new(Book::default(), &[], ReplayConfig::default());
        replay.prev = Some((10, Some(u64::MAX)));
        assert_eq!(replay.gap(1, 11, Some(u64::MAX)), None);
        assert!(matches!(
            replay.gap(1, 11, Some(0)),
            Some(Gap::BlockReversal { .. })
        ));
    }

    #[test]
    fn gaps_fail_or_are_recorded() {
        let blocks = [
            ev(
                0,
                10,
                Some(5),
                Class::Maker,
                EventKind::Add {
                    sz: Sz(1),
                    insert_before: None,
                },
            ),
            ev(
                1,
                20,
                Some(8),
                Class::Maker,
                EventKind::Add {
                    sz: Sz(1),
                    insert_before: None,
                },
            ),
        ];
        let mut r = Replay::new(Book::default(), &blocks, ReplayConfig::default());
        assert!(r.step().unwrap().is_ok());
        assert_eq!(
            r.step().unwrap(),
            Err(ReplayError::Gap(Gap::MissingBlocks {
                seq: 1,
                prev: 5,
                next: 8
            }))
        );
        // An error ends the replay: a loop that ignores errors still stops.
        assert!(r.step().is_none());
        assert!(r.step().is_none());
        assert_eq!(r.blocks_done(), 1);

        let back = [add(0, 20, Class::Maker), add(1, 10, Class::Maker)];
        let cfg = ReplayConfig {
            fail_on_gap: false,
            ..ReplayConfig::default()
        };
        let mut r = Replay::new(Book::default(), &back, cfg);
        assert_eq!(r.run(|_, _| {}), Ok(2));
        assert_eq!(
            r.gaps(),
            &[Gap::TimeReversal {
                seq: 1,
                prev_ts: 20,
                ts: 10
            }]
        );

        let jump = [
            add(0, 0, Class::Maker),
            add(1, 11_000_000_000, Class::Maker),
        ];
        let mut r = Replay::new(Book::default(), &jump, ReplayConfig::default());
        let err = r.run(|_, _| {}).unwrap_err();
        assert!(err.to_string().contains("jumped 11000 ms"), "{err}");
    }

    #[test]
    fn a_book_error_ends_the_replay() {
        // A fill for an order that was never added, then a valid block that
        // must not be reached.
        let events = [fill(0, 10, Class::Maker), add(1, 20, Class::Maker)];
        let mut r = Replay::new(Book::default(), &events, ReplayConfig::default());
        assert!(matches!(
            r.step(),
            Some(Err(ReplayError::Book {
                seq: 0,
                err: BookError::UnknownOid(0)
            }))
        ));
        assert!(r.step().is_none());
        assert_eq!((r.blocks_done(), r.position()), (0, 0));
        // `run` reports the same error.
        let mut r = Replay::new(Book::default(), &events, ReplayConfig::default());
        assert!(r.run(|_, _| {}).is_err());
    }

    #[test]
    fn block_heights_may_repeat_or_step_by_one() {
        let at = |seq: u64, ts: u64, height: u64| {
            let kind = EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            };
            ev(seq, ts, Some(height), Class::Maker, kind)
        };
        // Heights 5, 5 and 6 are in order, and a time may repeat from one
        // height to the next. 8 skips a height, and 7 goes back.
        let events = [
            at(0, 10, 5),
            at(1, 20, 5),
            at(2, 20, 6),
            at(3, 30, 8),
            at(4, 40, 7),
        ];
        let cfg = ReplayConfig {
            fail_on_gap: false,
            ..ReplayConfig::default()
        };
        let mut r = Replay::new(Book::default(), &events, cfg);
        assert_eq!(r.run(|_, _| {}), Ok(5));
        let skipped = Gap::MissingBlocks {
            seq: 3,
            prev: 6,
            next: 8,
        };
        let reversed = Gap::BlockReversal {
            seq: 4,
            prev: 8,
            next: 7,
        };
        assert_eq!(r.gaps(), &[skipped, reversed]);
    }

    #[derive(Default)]
    struct Trace(Vec<(char, u64)>);

    impl Observer for Trace {
        fn on_phase(&mut self, _: &Book, b: &Batch, phase: Class) {
            self.0
                .push((['l', 'm', 'c', 't'][phase as usize], u64::from(b.nth)));
        }
        fn on_event(&mut self, book: &Book, e: &Event) {
            // The book has not seen the event yet.
            assert_eq!(
                book.contains(e.oid),
                !matches!(e.kind, EventKind::Add { .. })
            );
            self.0.push(('e', e.seq));
        }
        fn on_batch_end(&mut self, _: &Book, b: &Batch) {
            self.0.push(('$', u64::from(b.nth)));
        }
        fn on_block_end(&mut self, _: &Book, b: &Block) {
            self.0.push(('#', b.index));
        }
    }

    #[test]
    fn a_step_stops_at_the_last_batch_before_a_same_time_height_gap() {
        // The first two events form two batches at height 5. The third
        // starts another block at the same time, after a missing height.
        let mut events = [
            add(0, 10, Class::Taker),
            add(1, 10, Class::Maker),
            add(2, 10, Class::Maker),
        ];
        for (e, height) in events.iter_mut().zip([5, 5, 7]) {
            e.block = Some(height);
        }
        let mut r = Replay::new(Book::default(), &events, ReplayConfig::default());
        let mut trace = Trace::default();
        let block = r.step_observed(&mut trace).unwrap().unwrap();
        assert_eq!((block.end, block.batches, r.book().len()), (2, 2, 2));
        let calls = trace.0.len();
        assert_eq!(
            r.step_observed(&mut trace),
            Some(Err(ReplayError::Gap(Gap::MissingBlocks {
                seq: 2,
                prev: 5,
                next: 7,
            })))
        );
        assert_eq!(trace.0.len(), calls);
        assert_eq!(r.position(), 2);
    }

    #[test]
    fn observer_sees_every_phase_in_order() {
        let v = [
            add(0, 10, Class::Maker),
            add(1, 10, Class::Taker),
            add(2, 10, Class::Maker),
        ];
        let mut r = Replay::new(Book::default(), &v, ReplayConfig::default());
        let mut t = Trace::default();
        while let Some(b) = r.step_observed(&mut t) {
            b.unwrap();
        }
        let batch0 = [('l', 0), ('m', 0), ('e', 0), ('c', 0), ('t', 0), ('e', 1)];
        let batch1 = [('l', 1), ('m', 1), ('e', 2), ('c', 1), ('t', 1)];
        let mut want = batch0.to_vec();
        want.push(('$', 0));
        want.extend(batch1);
        want.extend([('$', 1), ('#', 0)]);
        assert_eq!(t.0, want);
    }
}
