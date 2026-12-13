//! Deterministic replay driver with batch processing and gap detection
//! (DESIGN.md section 7, decision D3; ROADMAP.md M2).
//!
//! Events are applied in stream order, one batch at a time. A batch is a
//! maximal run of events with the same `ts` whose [`Class`] never decreases,
//! so each batch is (makers, then cancels, then takers), which is
//! Hyperliquid's documented in-batch order. The phase boundaries are exposed
//! so the simulator (M3) can place hypothetical orders in the right phase.
//!
//! The driver allocates nothing per event or per batch. A gap (time going
//! backwards, a time jump beyond the configured limit, or missing or
//! reversed block heights) is either a hard error or recorded, never skipped
//! silently.

use std::fmt;

use crate::book::{Book, BookError};
use crate::event::{Class, Event, Side};

/// One batch of events, as index ranges into the event slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Batch {
    /// Zero-based batch number.
    pub index: u64,
    /// Block time of every event in the batch.
    pub ts_ns: u64,
    /// Block height, if the source has one.
    pub block: Option<u64>,
    /// First event.
    pub start: usize,
    /// End of the maker phase (first non-maker event).
    pub maker_end: usize,
    /// End of the cancel phase (first taker event).
    pub cancel_end: usize,
    /// One past the last event.
    pub end: usize,
}

/// Split point of the next batch starting at `start`, without applying it.
pub fn next_batch(events: &[Event], start: usize, index: u64) -> Option<Batch> {
    let first = events.get(start)?;
    let (mut end, mut maker_end, mut cancel_end) = (start, None, None);
    let mut prev = Class::Maker;
    for e in &events[start..] {
        if e.ts_ns != first.ts_ns || e.block != first.block || e.class < prev {
            break;
        }
        if e.class > Class::Maker && maker_end.is_none() {
            maker_end = Some(end);
        }
        if e.class > Class::Cancel && cancel_end.is_none() {
            cancel_end = Some(end);
        }
        prev = e.class;
        end += 1;
    }
    Some(Batch {
        index,
        ts_ns: first.ts_ns,
        block: first.block,
        start,
        maker_end: maker_end.unwrap_or(end),
        cancel_end: cancel_end.unwrap_or(end),
        end,
    })
}

/// Hooks into a replay, for code that reacts to the book between events
/// (the simulator and the cancel-first study). All methods default to doing
/// nothing.
pub trait Observer {
    /// A phase of `batch` is about to start; `book` is the state before its
    /// first event. Called for every phase of every batch, even empty ones.
    fn on_phase(&mut self, _book: &Book, _batch: &Batch, _phase: Class) {}
    /// `event` is about to be applied to `book`.
    fn on_event(&mut self, _book: &Book, _event: &Event) {}
    /// `batch` is fully applied.
    fn on_batch_end(&mut self, _book: &Book, _batch: &Batch) {}
}

impl Observer for () {}

/// A discontinuity in the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    /// Time went backwards between batches.
    TimeReversal {
        /// First event of the later batch.
        seq: u64,
        /// Previous batch time.
        prev_ts: u64,
        /// This batch time.
        ts: u64,
    },
    /// Time jumped forward by more than `ReplayConfig::max_time_gap_ns`.
    TimeJump {
        /// First event of the later batch.
        seq: u64,
        /// Previous batch time.
        prev_ts: u64,
        /// This batch time.
        ts: u64,
    },
    /// Block heights skipped.
    MissingBlocks {
        /// First event of the later batch.
        seq: u64,
        /// Previous height.
        prev: u64,
        /// This height.
        next: u64,
    },
    /// Block height went backwards.
    BlockReversal {
        /// First event of the later batch.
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
            Self::Gap(g) => write!(f, "gap: {g}"),
            Self::Book { seq, err } => write!(f, "event {seq}: {err}"),
        }
    }
}

impl std::error::Error for ReplayError {}

/// Replay settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayConfig {
    /// Largest allowed forward time step between batches.
    pub max_time_gap_ns: u64,
    /// Fail on the first gap (default) instead of recording it.
    pub fail_on_gap: bool,
}

impl Default for ReplayConfig {
    fn default() -> Self {
        Self {
            max_time_gap_ns: 10_000_000_000,
            fail_on_gap: true,
        }
    }
}

/// Replay state over a slice of events.
#[derive(Debug)]
pub struct Replay<'a> {
    book: Book,
    events: &'a [Event],
    pos: usize,
    next_index: u64,
    prev: Option<(u64, Option<u64>)>,
    cfg: ReplayConfig,
    gaps: Vec<Gap>,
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
            cfg,
            gaps: Vec::new(),
        }
    }

    /// The book after the last applied batch.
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

    /// Number of batches applied so far (the index of the next batch).
    pub fn batches_done(&self) -> u64 {
        self.next_index
    }

    /// The events being replayed.
    pub fn events(&self) -> &'a [Event] {
        self.events
    }

    /// Apply the next batch. `None` at the end of input.
    pub fn step(&mut self) -> Option<Result<Batch, ReplayError>> {
        self.step_observed(&mut ())
    }

    /// Apply the next batch, reporting each phase start and each event to
    /// `obs` before it is applied. Every batch reports all three phases, in
    /// order, even when a phase is empty.
    pub fn step_observed<O: Observer + ?Sized>(
        &mut self,
        obs: &mut O,
    ) -> Option<Result<Batch, ReplayError>> {
        let b = next_batch(self.events, self.pos, self.next_index)?;
        let seq = self.events[b.start].seq;
        if let Some(gap) = self.gap(seq, b.ts_ns, b.block) {
            if self.cfg.fail_on_gap {
                return Some(Err(ReplayError::Gap(gap)));
            }
            self.gaps.push(gap);
        }
        for (phase, lo, hi) in [
            (Class::Maker, b.start, b.maker_end),
            (Class::Cancel, b.maker_end, b.cancel_end),
            (Class::Taker, b.cancel_end, b.end),
        ] {
            obs.on_phase(&self.book, &b, phase);
            for e in &self.events[lo..hi] {
                obs.on_event(&self.book, e);
                if let Err(err) = self.book.apply(e) {
                    return Some(Err(ReplayError::Book { seq: e.seq, err }));
                }
            }
        }
        obs.on_batch_end(&self.book, &b);
        self.prev = Some((b.ts_ns, b.block));
        self.pos = b.end;
        self.next_index += 1;
        Some(Ok(b))
    }

    /// Apply all batches, calling `on_batch` after each one.
    ///
    /// # Errors
    ///
    /// Returns the first [`ReplayError`]: a gap when `fail_on_gap` is set, or an event
    /// the book rejects.
    pub fn run(&mut self, mut on_batch: impl FnMut(&Book, &Batch)) -> Result<u64, ReplayError> {
        while let Some(b) = self.step() {
            let b = b?;
            on_batch(&self.book, &b);
        }
        Ok(self.next_index)
    }

    fn gap(&self, seq: u64, ts: u64, block: Option<u64>) -> Option<Gap> {
        let (prev_ts, prev_block) = self.prev?;
        if let (Some(prev), Some(next)) = (prev_block, block) {
            if next < prev {
                return Some(Gap::BlockReversal { seq, prev, next });
            }
            if next > prev + 1 {
                return Some(Gap::MissingBlocks { seq, prev, next });
            }
        }
        if ts < prev_ts {
            return Some(Gap::TimeReversal { seq, prev_ts, ts });
        }
        if ts - prev_ts > self.cfg.max_time_gap_ns {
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

    /// Mix a batch and the book state after it: batch bounds, best prices,
    /// and size and count of the top `depth` levels per side.
    pub fn write_batch(&mut self, book: &Book, b: &Batch, depth: usize) {
        for v in [
            b.index,
            b.ts_ns,
            b.block.unwrap_or(u64::MAX),
            b.start as u64,
            b.maker_end as u64,
            b.cancel_end as u64,
            b.end as u64,
            book.len() as u64,
        ] {
            self.write(v);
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

    #[test]
    fn batches_split_on_class_drop_and_time() {
        let mut v = vec![
            add(0, 10, Class::Maker),
            add(1, 10, Class::Maker),
            add(2, 10, Class::Taker),
            add(3, 10, Class::Maker), // class drops: new batch, same ts
            add(4, 20, Class::Maker), // new ts
        ];
        v.insert(
            3,
            ev(
                9,
                10,
                None,
                Class::Taker,
                EventKind::Remove {
                    reason: RemoveReason::Fill,
                },
            ),
        );
        v[3].oid = 0;
        let b0 = next_batch(&v, 0, 0).unwrap();
        assert_eq!(
            (b0.start, b0.maker_end, b0.cancel_end, b0.end),
            (0, 2, 2, 4)
        );
        let b1 = next_batch(&v, b0.end, 1).unwrap();
        assert_eq!((b1.start, b1.end, b1.ts_ns), (4, 5, 10));
        let b2 = next_batch(&v, b1.end, 2).unwrap();
        assert_eq!((b2.start, b2.end, b2.ts_ns), (5, 6, 20));
        assert!(next_batch(&v, b2.end, 3).is_none());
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

    #[derive(Default)]
    struct Trace(Vec<(char, u64)>);

    impl Observer for Trace {
        fn on_phase(&mut self, _: &Book, b: &Batch, phase: Class) {
            self.0.push((['m', 'c', 't'][phase as usize - 1], b.index));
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
            self.0.push(('$', b.index));
        }
    }

    #[test]
    fn observer_sees_every_phase_in_order() {
        let v = [add(0, 10, Class::Maker), add(1, 10, Class::Taker)];
        let mut r = Replay::new(Book::default(), &v, ReplayConfig::default());
        let mut t = Trace::default();
        while let Some(b) = r.step_observed(&mut t) {
            b.unwrap();
        }
        assert_eq!(
            t.0,
            [('m', 0), ('e', 0), ('c', 0), ('t', 0), ('e', 1), ('$', 0)]
        );
    }
}
