//! Export to hftbacktest's L3 (market-by-order) feed format (ROADMAP.md M3).
//!
//! hftbacktest (MIT, <https://github.com/nkaz001/hftbacktest>) reads feed
//! data as a `NumPy` `.npy` structured array of 64-byte events. The layout and
//! flag values here were checked against its source at commit `5f3ec40`
//! (`hftbacktest/src/types.rs` and `backtest/data/npy/mod.rs`).
//!
//! Mapping, per resting order (side flag `BUY_EVENT` for bids, `SELL_EVENT`
//! for asks, plus `EXCH_EVENT | LOCAL_EVENT` on every event):
//!
//! - orders resting at the start: `ADD_ORDER_EVENT` in queue order, stamped
//!   with the first event's time;
//! - `Add`: `ADD_ORDER_EVENT`;
//! - `Fill`: `FILL_EVENT` with the traded size, and `MODIFY_ORDER_EVENT`
//!   with the size left, or `CANCEL_ORDER_EVENT` when nothing is left (the
//!   later `remove` diff is then dropped). hftbacktest's L3 exchange model
//!   does not change its depth on a `FILL_EVENT`, hence the second event.
//!   It uses the `FILL_EVENT` to fill backtest orders: those ahead of the
//!   filled order in its queue, and those at better prices than the fill,
//!   up to the best price its depth shows at that moment. Its source notes
//!   that a fill has to come before the cancel that may move the best
//!   price (`backtest/models/queue.rs`). So a run of fills on one side of
//!   the book inside one block, which is one aggressing order sweeping the
//!   book or several arriving back to back, is written as all its
//!   `FILL_EVENT`s first and then the depth changes they cause, in the
//!   same order. Versions up to 0.1.1 wrote the depth change right after
//!   each fill, so hftbacktest passed over a backtest order at the first
//!   level of a sweep through two levels;
//! - `Resize`: `MODIFY_ORDER_EVENT` (a smaller size keeps queue priority in
//!   hftbacktest, as on Hyperliquid);
//! - `Remove`: `CANCEL_ORDER_EVENT`.
//!
//! `tests/hftbacktest_crate.rs` runs the export inside hftbacktest 0.9.4: it
//! rebuilds the same book, and the test compares its fills of resting
//! orders with [`crate::sim`]'s.
//!
//! Prices and sizes become `f64` here, at the boundary, and nowhere else.

mod clock;
mod staging;

use std::io::{self, Seek, SeekFrom, Write};
use std::path::PathBuf;

use rustc_hash::FxHashSet;

use crate::book::{Book, BookError};
use crate::event::{Event, EventKind, Side};
use crate::num::{Px, Scale, Sz};
use crate::reconcile::{Reconciled, Violation};
use crate::replay::ReplayConfig;
use crate::source::{Market, Source, SourceError, Window};

/// Event flags and codes from hftbacktest's `types.rs`.
pub mod flags {
    /// Exchange-side event.
    pub const EXCH_EVENT: u64 = 1 << 31;
    /// Local-side event.
    pub const LOCAL_EVENT: u64 = 1 << 30;
    /// Buy side.
    pub const BUY_EVENT: u64 = 1 << 29;
    /// Sell side.
    pub const SELL_EVENT: u64 = 1 << 28;
    /// L3: a new order rests.
    pub const ADD_ORDER_EVENT: u64 = 10;
    /// L3: an order is removed.
    pub const CANCEL_ORDER_EVENT: u64 = 11;
    /// L3: an order's price or size changes.
    pub const MODIFY_ORDER_EVENT: u64 = 12;
    /// L3: a resting order trades.
    pub const FILL_EVENT: u64 = 13;
}

/// One hftbacktest feed event (`hftbacktest::types::Event`, 64 bytes).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HbtEvent {
    /// Flags and event code.
    pub ev: u64,
    /// Exchange time, ns.
    pub exch_ts: i64,
    /// Local receive time, ns.
    pub local_ts: i64,
    /// Price.
    pub px: f64,
    /// Size.
    pub qty: f64,
    /// Order id.
    pub order_id: u64,
    /// Reserved, written as 0.
    pub ival: i64,
    /// Reserved, written as 0.
    pub fval: f64,
}

/// Size of one record.
pub const RECORD_LEN: usize = 64;

/// `NumPy` `descr` of the record, in hftbacktest's field order.
pub const DESCR: &str = "[('ev', '<u8'), ('exch_ts', '<i8'), ('local_ts', '<i8'), \
('px', '<f8'), ('qty', '<f8'), ('order_id', '<u8'), ('ival', '<i8'), ('fval', '<f8'), ]";

/// What the export could not carry over, and what it wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExportReport {
    /// Records written.
    pub records: usize,
    /// Orders resting when the export starts, written as adds first.
    pub seeded_orders: usize,
    /// Replay events converted.
    pub events: usize,
    /// Adds that Hyperliquid placed in front of a resting order
    /// (`insertBefore`, ALO priority fees). hftbacktest's L3 feed has no
    /// way to say where an add goes: its queue model appends every add to
    /// the back of its level. These orders sit behind where they really
    /// were.
    pub insert_before_adds: usize,
    /// Resting orders those adds went in front of, summed over the adds:
    /// each one is followed in hftbacktest's queue by an order that was
    /// really ahead of it. A backtest order resting behind any of them is
    /// short that add's size in its queue, so it fills early; one resting
    /// ahead of them is not affected. Total size and the levels' contents
    /// are exact either way.
    pub orders_jumped: usize,
}

/// Converts replay events to hftbacktest events a piece at a time, so a
/// long range can be exported one verified window after another (see
/// [`crate::source::NodeDir::segments`]).
pub struct Converter {
    px_div: f64,
    sz_div: f64,
    feed_latency_ns: i64,
    /// The book before the first event, until the seed is written.
    seed: Option<Book>,
    /// The replayed book, to measure `insertBefore` placements; `None` in
    /// [`convert`], which does not count them.
    book: Option<Book>,
    /// Orders the feed has already deleted because a fill or a resize left
    /// them empty: their `remove` writes nothing.
    deleted: FxHashSet<u64>,
    /// The depth changes of the current run of fills.
    depth: Vec<HbtEvent>,
    /// The run's block time and side.
    run: Option<(u64, Side)>,
    report: ExportReport,
    last_time: Option<u64>,
}

impl Converter {
    /// Start from `start`, the book before the first event. `feed_latency_ns`
    /// is added to the exchange time to get `local_ts`; pass 0 to model
    /// latency inside hftbacktest instead.
    #[must_use]
    pub fn new(start: &Book, scale: Scale, feed_latency_ns: i64) -> Self {
        let mut c = Self::untracked(start, scale, feed_latency_ns);
        c.book = Some(start.clone());
        c
    }

    fn untracked(start: &Book, scale: Scale, feed_latency_ns: i64) -> Self {
        Self {
            px_div: 10f64.powi(i32::try_from(scale.px_decimals).unwrap_or(0)),
            sz_div: 10f64.powi(i32::try_from(scale.sz_decimals).unwrap_or(0)),
            feed_latency_ns,
            seed: Some(start.clone()),
            book: None,
            deleted: FxHashSet::default(),
            depth: Vec::new(),
            run: None,
            last_time: None,
            report: ExportReport {
                seeded_orders: start.len(),
                ..ExportReport::default()
            },
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn ev(&self, code: u64, side: Side, ts: u64, px: Px, sz: Sz, oid: u64) -> HbtEvent {
        let side = match side {
            Side::Bid => flags::BUY_EVENT,
            Side::Ask => flags::SELL_EVENT,
        };
        let exch_ts = i64::try_from(ts).unwrap_or(i64::MAX);
        HbtEvent {
            ev: flags::EXCH_EVENT | flags::LOCAL_EVENT | side | code,
            exch_ts,
            local_ts: exch_ts.saturating_add(self.feed_latency_ns),
            px: px.0 as f64 / self.px_div,
            qty: sz.0 as f64 / self.sz_div,
            order_id: oid,
            ival: 0,
            fval: 0.0,
        }
    }

    /// Check that the next window starts from the book the events so far
    /// end with. Its own seed is not written again.
    ///
    /// # Errors
    ///
    /// The first difference, if the books differ (only from
    /// [`Self::new`]; an untracked converter cannot check).
    pub fn continue_from(&self, start: &Book) -> Result<(), String> {
        let have = self.book.as_ref().or(self.seed.as_ref());
        match have.and_then(|b| b.snapshot().diff(&start.snapshot())) {
            None => Ok(()),
            Some(d) => Err(format!(
                "the next window does not start where the last one ended: {d}"
            )),
        }
    }

    /// Write the starting book as adds in queue order, stamped `t0`.
    fn write_seed(&mut self, t0: u64, out: &mut Vec<HbtEvent>) {
        let Some(start) = self.seed.take() else {
            return;
        };
        for side in [Side::Bid, Side::Ask] {
            for (px, _) in start.levels_best_first(side) {
                for (oid, sz) in start.level_orders(side, px) {
                    out.push(self.ev(flags::ADD_ORDER_EVENT, side, t0, px, sz, oid));
                }
            }
        }
    }

    /// Check the entire chunk's clock and then convert as in [`Self::push`].
    /// Use this for each chunk, including empty inputs. Exchange times must
    /// be nondecreasing across calls. Feed latency must be nonnegative and
    /// local time strictly below the consumer's end sentinel (`i64::MAX`).
    ///
    /// # Errors
    ///
    /// Invalid clocks return [`ExportError::Io`] with [`io::ErrorKind::InvalidInput`]
    /// before any mutation. A book error can leave a partially applied chunk.
    pub fn push_checked(
        &mut self,
        events: &[Event],
        out: &mut Vec<HbtEvent>,
    ) -> Result<(), ExportError> {
        clock::validate(events, self.feed_latency_ns, self.last_time)?;
        self.push(events, out).map_err(ExportError::Book)
    }

    /// Convert the next events, in execution order, appending to `out`.
    /// This low-level method saturates out-of-range timestamps. Prefer
    /// [`Self::push_checked`] for data whose clocks have not been checked.
    /// The depth changes of a run of fills still open at the end are held
    /// until the next call or [`Self::finish`].
    ///
    /// # Errors
    ///
    /// [`BookError`] if an event does not fit the book (only from
    /// [`Self::new`], which replays the events to count `insertBefore`
    /// placements). Verified data never fails.
    pub fn push(&mut self, events: &[Event], out: &mut Vec<HbtEvent>) -> Result<(), BookError> {
        let before = out.len();
        if let Some(first) = events.first() {
            self.write_seed(first.ts_ns, out);
        }
        out.reserve(events.len() * 11 / 10);
        for e in events {
            if let Some(book) = self.book.as_mut() {
                if let EventKind::Add {
                    insert_before: Some(anchor),
                    ..
                } = e.kind
                {
                    let level = book.level_orders(e.side, e.px);
                    let at = level.iter().position(|&(oid, _)| oid == anchor);
                    self.report.insert_before_adds += 1;
                    self.report.orders_jumped += at.map_or(0, |i| level.len() - i);
                }
                book.apply(e)?;
            }
            self.convert_one(e, out);
        }
        if let Some(last) = events.last() {
            self.last_time = Some(last.ts_ns);
        }
        self.report.events += events.len();
        self.report.records += out.len() - before;
        Ok(())
    }

    fn convert_one(&mut self, e: &Event, out: &mut Vec<HbtEvent>) {
        let mk = |c: &Self, code, sz| c.ev(code, e.side, e.ts_ns, e.px, sz, e.oid);
        let emptied = matches!(e.kind, EventKind::Remove { .. }) && self.deleted.contains(&e.oid);
        let continues =
            matches!(e.kind, EventKind::Fill { .. }) && self.run == Some((e.ts_ns, e.side));
        // The remove of an order a fill emptied writes nothing, so it does
        // not end a run either.
        if !continues && !emptied {
            out.append(&mut self.depth);
            self.run = None;
        }
        match e.kind {
            EventKind::Add { sz, .. } => out.push(mk(self, flags::ADD_ORDER_EVENT, sz)),
            EventKind::Fill { before, after } => {
                self.run = Some((e.ts_ns, e.side));
                out.push(mk(
                    self,
                    flags::FILL_EVENT,
                    Sz(before.0.saturating_sub(after.0)),
                ));
                if after.0 == 0 {
                    let d = mk(self, flags::CANCEL_ORDER_EVENT, Sz(0));
                    self.depth.push(d);
                    self.deleted.insert(e.oid);
                } else {
                    let d = mk(self, flags::MODIFY_ORDER_EVENT, after);
                    self.depth.push(d);
                }
            }
            EventKind::Resize { after, .. } => {
                if after.0 == 0 {
                    out.push(mk(self, flags::CANCEL_ORDER_EVENT, Sz(0)));
                    self.deleted.insert(e.oid);
                } else {
                    out.push(mk(self, flags::MODIFY_ORDER_EVENT, after));
                }
            }
            EventKind::Remove { .. } => {
                if !self.deleted.remove(&e.oid) {
                    out.push(mk(self, flags::CANCEL_ORDER_EVENT, Sz(0)));
                }
            }
        }
    }

    /// Write what is held back (the seed, if no event came, stamped 0) and
    /// return the report.
    pub fn finish(mut self, out: &mut Vec<HbtEvent>) -> ExportReport {
        let before = out.len();
        self.write_seed(0, out);
        out.append(&mut self.depth);
        self.report.records += out.len() - before;
        self.report
    }
}

/// Convert a replay to hftbacktest events.
///
/// `start` is the book before the first event (the seeded book).
/// `feed_latency_ns` is added to the exchange time to get `local_ts`; pass
/// 0 to model latency inside hftbacktest instead. Use [`export`] to also
/// count what the format cannot express.
#[must_use]
pub fn convert(
    start: &Book,
    events: &[Event],
    scale: Scale,
    feed_latency_ns: i64,
) -> Vec<HbtEvent> {
    let mut c = Converter::untracked(start, scale, feed_latency_ns);
    let mut out = Vec::with_capacity(start.len() + events.len() * 11 / 10);
    c.push(events, &mut out)
        .expect("an untracked converter never fails");
    c.finish(&mut out);
    out
}

/// Convert a verified replay, and count the `insertBefore` placements the
/// feed cannot carry ([`ExportReport`]).
///
/// # Errors
///
/// [`BookError`] if an event does not fit the book; a verified replay never
/// fails.
pub fn export(
    verified: Reconciled<'_>,
    scale: Scale,
    feed_latency_ns: i64,
) -> Result<(Vec<HbtEvent>, ExportReport), BookError> {
    let replay = verified.into_replay();
    let mut c = Converter::new(replay.book(), scale, feed_latency_ns);
    let mut out = Vec::new();
    c.push(replay.events(), &mut out)?;
    let report = c.finish(&mut out);
    Ok((out, report))
}

/// Why an export to files failed.
#[derive(Debug)]
pub enum ExportError {
    /// Finding or reading the data failed.
    Source(SourceError),
    /// The data did not verify; nothing unverified is exported.
    Verify(Violation),
    /// An event did not fit the book.
    Book(BookError),
    /// A window's starting book differs from where the last one ended.
    Seam(String),
    /// Destination, clock validation or writing failed.
    Io(io::Error),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Source(e) => write!(f, "{e}"),
            Self::Verify(e) => write!(f, "not verified, nothing exported: {e}"),
            Self::Book(e) => write!(f, "{e}"),
            Self::Seam(e) => write!(f, "{e}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ExportError {}

/// Observed bounds of a verified export, independent of requested block limits.
/// Source times exclude synthetic seed adds and include suppressed removes.
#[derive(Clone, Debug, serde::Serialize)]
#[non_exhaustive]
pub struct FeedAudit {
    /// Verified input windows, including windows with no market activity.
    pub windows: usize,
    /// Constant local receive delay, in nanoseconds.
    pub feed_latency_ns: i64,
    /// First and last source event times, absent for an empty event stream.
    pub event_times_ns: Option<[u64; 2]>,
    /// First and last event heights when both are available.
    pub event_blocks: Option<[u64; 2]>,
    /// First and last emitted exchange times, including seed records.
    pub exchange_times_ns: Option<[i64; 2]>,
    /// First and last emitted local receive times, including seed records.
    pub local_times_ns: Option<[i64; 2]>,
}

impl FeedAudit {
    fn observe(&mut self, events: &[Event], records: &[HbtEvent]) {
        if let (Some(first), Some(last)) = (events.first(), events.last()) {
            self.event_blocks = match self.event_times_ns {
                None => first.block,
                Some(_) => self.event_blocks.map(|b| b[0]),
            }
            .zip(last.block)
            .map(|(a, b)| [a, b]);
            self.event_times_ns.get_or_insert([first.ts_ns; 2])[1] = last.ts_ns;
        }
        if let (Some(first), Some(last)) = (records.first(), records.last()) {
            self.exchange_times_ns.get_or_insert([first.exch_ts; 2])[1] = last.exch_ts;
            self.local_times_ns.get_or_insert([first.local_ts; 2])[1] = last.local_ts;
        }
    }
}

/// A market's conversion counts and observed clock bounds.
#[derive(Clone, Debug, serde::Serialize)]
#[non_exhaustive]
pub struct AuditedExport {
    /// Standard conversion counts.
    pub report: ExportReport,
    /// Verified windows and time ranges.
    pub audit: FeedAudit,
}

/// Export several markets to one hftbacktest `.npy` file each. Reads and
/// verifies one window at a time, checking book and clock continuity.
/// All files are staged beside their destinations and flushed before any
/// regular file is replaced. Publication is atomic per file. If a rename
/// fails, earlier markets may already have been published.
///
/// # Errors
///
/// [`ExportError`] on invalid paths, clocks, source, verification or I/O.
///
/// # Panics
///
/// If `paths` and `markets` differ in length.
pub fn export_files<S: Source>(
    src: &S,
    markets: &[Market],
    windows: &[Window],
    paths: &[PathBuf],
    feed_latency_ns: i64,
) -> Result<Vec<ExportReport>, ExportError> {
    Ok(
        export_files_audited(src, markets, windows, paths, feed_latency_ns)?
            .into_iter()
            .map(|r| r.report)
            .collect(),
    )
}

/// Like [`export_files`], including clock and event bounds from the same pass.
///
/// # Errors
///
/// As [`export_files`].
///
/// # Panics
///
/// If `paths` and `markets` differ in length.
pub fn export_files_audited<S: Source>(
    src: &S,
    markets: &[Market],
    windows: &[Window],
    paths: &[PathBuf],
    feed_latency_ns: i64,
) -> Result<Vec<AuditedExport>, ExportError> {
    assert_eq!(markets.len(), paths.len(), "one path per market");
    clock::validate_latency(feed_latency_ns)?;
    let mut files = staging::stage(paths).map_err(ExportError::Io)?;
    let mut writers = files
        .iter_mut()
        .map(|f| NpyWriter::new(io::BufWriter::new(f)))
        .collect::<io::Result<Vec<_>>>()
        .map_err(ExportError::Io)?;
    let mut audits = vec![
        FeedAudit {
            windows: windows.len(),
            feed_latency_ns,
            event_times_ns: None,
            event_blocks: None,
            exchange_times_ns: None,
            local_times_ns: None
        };
        markets.len()
    ];
    let mut conv: Vec<Option<Converter>> = markets.iter().map(|_| None).collect();
    let mut out = Vec::new();
    for &w in windows {
        let loaded = src.load_many(markets, w).map_err(ExportError::Source)?;
        if loaded.len() != markets.len() {
            return Err(ExportError::Seam(
                "source returned the wrong number of markets".into(),
            ));
        }
        for (i, l) in loaded.iter().enumerate() {
            let replay = l
                .verify(ReplayConfig::default())
                .map_err(ExportError::Verify)?
                .into_replay();
            let c = match &mut conv[i] {
                Some(c) => {
                    c.continue_from(replay.book())
                        .map_err(|d| ExportError::Seam(format!("{}: {d}", markets[i].coin)))?;
                    c
                }
                slot @ None => slot.insert(Converter::new(
                    replay.book(),
                    markets[i].scale,
                    feed_latency_ns,
                )),
            };
            out.clear();
            c.push_checked(replay.events(), &mut out)?;
            audits[i].observe(replay.events(), &out);
            writers[i].write(&out).map_err(ExportError::Io)?;
        }
    }
    let mut reports = Vec::with_capacity(markets.len());
    for ((c, mut w), mut audit) in conv.into_iter().zip(writers).zip(audits) {
        let report = if let Some(c) = c {
            out.clear();
            let report = c.finish(&mut out);
            audit.observe(&[], &out);
            w.write(&out).map_err(ExportError::Io)?;
            report
        } else {
            ExportReport::default()
        };
        w.finish().map_err(ExportError::Io)?;
        reports.push(AuditedExport { report, audit });
    }
    staging::publish(files, paths).map_err(ExportError::Io)?;
    Ok(reports)
}

/// Stage a complete in-memory feed, flushing before replacing a regular file.
/// The caller provides already checked records, as for [`write_npy`].
///
/// # Errors
///
/// Returns destination validation and I/O errors.
pub fn save_npy(path: &std::path::Path, records: &[HbtEvent]) -> io::Result<()> {
    let paths = [path.to_path_buf()];
    let mut files = staging::stage(&paths)?;
    let mut writer = io::BufWriter::new(&mut files[0]);
    write_npy(&mut writer, records)?;
    writer.flush()?;
    drop(writer);
    staging::publish(files, &paths)
}

/// The `.npy` header for `n` records, laid out as hftbacktest writes it:
/// version 1.0, padded so the data starts on a 64-byte boundary (its
/// reader rejects anything else).
///
/// # Panics
///
/// Does not panic in practice: any `usize` shape gives a header under 256 bytes,
/// far below the 64 KiB a version 1.0 header allows.
pub fn npy_header(n: usize) -> Vec<u8> {
    npy_header_at_least(n, 0)
}

/// [`npy_header`], padded with spaces to at least `len` bytes (rounded up to
/// a multiple of 64). `NumPy` and hftbacktest read the padding as
/// whitespace.
fn npy_header_at_least(n: usize, len: usize) -> Vec<u8> {
    let mut dict = format!("{{'descr': {DESCR}, 'fortran_order': False, 'shape': ({n}, )}}");
    let unpadded = 10 + dict.len() + 1;
    let total = unpadded.max(len).next_multiple_of(64);
    dict.extend(std::iter::repeat_n(' ', total - unpadded));
    dict.push('\n');
    let len = u16::try_from(dict.len()).expect("header under 64 KiB");
    let mut h = b"\x93NUMPY\x01\x00".to_vec();
    h.extend_from_slice(&len.to_le_bytes());
    h.extend_from_slice(dict.as_bytes());
    h
}

/// Writes an `.npy` file a batch of records at a time, without knowing the
/// count up front: the header leaves room for any count and is rewritten
/// by [`Self::finish`].
pub struct NpyWriter<W: Write + Seek> {
    w: W,
    n: usize,
    header_len: usize,
}

impl<W: Write + Seek> NpyWriter<W> {
    /// Reserve the header.
    ///
    /// # Errors
    ///
    /// Returns any error from the writer.
    pub fn new(mut w: W) -> io::Result<Self> {
        let h = npy_header(usize::MAX);
        w.write_all(&h)?;
        Ok(Self {
            w,
            n: 0,
            header_len: h.len(),
        })
    }

    /// Append records.
    ///
    /// # Errors
    ///
    /// Returns any error from the writer.
    pub fn write(&mut self, events: &[HbtEvent]) -> io::Result<()> {
        write_records(&mut self.w, events)?;
        self.n += events.len();
        Ok(())
    }

    /// Records written so far.
    #[must_use]
    pub fn len(&self) -> usize {
        self.n
    }

    /// No record written yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// Write the final header and return the writer.
    ///
    /// # Errors
    ///
    /// Returns any error from the writer.
    pub fn finish(mut self) -> io::Result<W> {
        let h = npy_header_at_least(self.n, self.header_len);
        debug_assert_eq!(h.len(), self.header_len);
        self.w.seek(SeekFrom::Start(0))?;
        self.w.write_all(&h)?;
        self.w.seek(SeekFrom::End(0))?;
        self.w.flush()?;
        Ok(self.w)
    }
}

/// Write events as an hftbacktest-readable `.npy` file.
///
/// # Errors
///
/// Returns any error from the writer.
pub fn write_npy<W: Write>(w: &mut W, events: &[HbtEvent]) -> io::Result<()> {
    w.write_all(&npy_header(events.len()))?;
    write_records(w, events)
}

fn write_records<W: Write>(w: &mut W, events: &[HbtEvent]) -> io::Result<()> {
    let mut rec = [0u8; RECORD_LEN];
    for e in events {
        for (i, word) in [
            e.ev.to_le_bytes(),
            e.exch_ts.to_le_bytes(),
            e.local_ts.to_le_bytes(),
            e.px.to_le_bytes(),
            e.qty.to_le_bytes(),
            e.order_id.to_le_bytes(),
            e.ival.to_le_bytes(),
            e.fval.to_le_bytes(),
        ]
        .into_iter()
        .enumerate()
        {
            rec[i * 8..i * 8 + 8].copy_from_slice(&word);
        }
        w.write_all(&rec)?;
    }
    Ok(())
}

/// Read a `.npy` file written by [`write_npy`] (or by hftbacktest with the
/// same record type). Checks the magic, version, `descr`, and alignment.
///
/// # Errors
///
/// Returns a description of the problem if the bytes are not a version 1.0 `.npy` with
/// this record layout, a 64-byte-aligned data start and a whole number of records.
pub fn read_npy(bytes: &[u8]) -> Result<Vec<HbtEvent>, String> {
    if bytes.len() < 10 || &bytes[..8] != b"\x93NUMPY\x01\x00" {
        return Err("not a version 1.0 .npy file".into());
    }
    let hlen = usize::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    let start = 10 + hlen;
    let header = bytes
        .get(10..start)
        .and_then(|h| std::str::from_utf8(h).ok())
        .ok_or("bad header")?;
    if !header.contains(&format!("'descr': {DESCR}")) {
        return Err(format!("unexpected descr in {header:?}"));
    }
    if start % 64 != 0 {
        return Err(format!("data starts at {start}, not 64-byte aligned"));
    }
    let data = &bytes[start..];
    if !data.len().is_multiple_of(RECORD_LEN) {
        return Err("data is not a whole number of records".into());
    }
    let word = |r: &[u8], i: usize| -> [u8; 8] { r[i * 8..i * 8 + 8].try_into().unwrap() };
    Ok(data
        .as_chunks::<RECORD_LEN>()
        .0
        .iter()
        .map(|r| HbtEvent {
            ev: u64::from_le_bytes(word(r, 0)),
            exch_ts: i64::from_le_bytes(word(r, 1)),
            local_ts: i64::from_le_bytes(word(r, 2)),
            px: f64::from_le_bytes(word(r, 3)),
            qty: f64::from_le_bytes(word(r, 4)),
            order_id: u64::from_le_bytes(word(r, 5)),
            ival: i64::from_le_bytes(word(r, 6)),
            fval: f64::from_le_bytes(word(r, 7)),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Class, RemoveReason};

    const BID: Side = Side::Bid;
    const ASK: Side = Side::Ask;

    fn ev(ts: u64, oid: u64, side: Side, px: i64, kind: EventKind) -> Event {
        Event {
            ts_ns: ts,
            block: None,
            seq: 0,
            oid,
            side,
            px: Px(px),
            kind,
            class: Class::Taker,
        }
    }

    fn add(oid: u64, side: Side, px: i64) -> Event {
        let kind = EventKind::Add {
            sz: Sz(100_000),
            insert_before: None,
        };
        ev(0, oid, side, px, kind)
    }

    fn fill(ts: u64, oid: u64, side: Side, px: i64, before: u64, after: u64) -> Event {
        let kind = EventKind::Fill {
            before: Sz(before),
            after: Sz(after),
        };
        ev(ts, oid, side, px, kind)
    }

    fn filled(ts: u64, oid: u64, side: Side, px: i64) -> Event {
        let kind = EventKind::Remove {
            reason: RemoveReason::Fill,
        };
        ev(ts, oid, side, px, kind)
    }

    /// Event code, order id and size of every converted event. Sizes have
    /// five decimals, so `Sz(100_000)` is 1.0.
    fn converted(events: &[Event]) -> Vec<(u64, u64, f64)> {
        convert(&Book::default(), events, Scale::perp(5), 0)
            .iter()
            .map(|e| (e.ev & 0xff, e.order_id, e.qty))
            .collect()
    }

    #[test]
    fn rejected_chunk_does_not_advance_the_book_or_clock() {
        let mut c = Converter::new(&Book::default(), Scale::perp(5), 1);
        let mut out = Vec::new();
        let mut first = add(1, Side::Bid, 100);
        first.ts_ns = 4;
        let mut second = add(2, Side::Bid, 101);
        second.ts_ns = i64::MAX.unsigned_abs() - 1;
        assert!(c.push_checked(&[first, second], &mut out).is_err());
        assert_eq!(out.len(), 0);
        c.push_checked(&[first], &mut out).unwrap();
        second.ts_ns = 3;
        assert!(
            c.push_checked(std::slice::from_ref(&second), &mut out)
                .is_err()
        );
        assert_eq!(out.len(), 1);
        second.ts_ns = 4;
        c.push_checked(&[second], &mut out).unwrap();
        assert_eq!(c.finish(&mut out).records, 2);
        assert_eq!(out[1].local_ts, 5);
    }

    /// Audit finding 5: v0.1.1 wrote each depth change right after its
    /// fill. The first order's delete then moved hftbacktest's best bid to
    /// 99.9 before the fill there, so hftbacktest never saw that the sell
    /// had traded through 100.0.
    #[test]
    fn a_sweep_writes_its_fills_before_the_depth_changes() {
        // One sell takes all of the bid at 100.0 and 0.6 of the bid at 99.9.
        let events = [
            add(1, BID, 1000),
            add(2, BID, 999),
            fill(10, 1, BID, 1000, 100_000, 0),
            fill(10, 2, BID, 999, 100_000, 40_000),
            filled(10, 1, BID, 1000),
        ];
        let want = [
            (flags::ADD_ORDER_EVENT, 1, 1.0),
            (flags::ADD_ORDER_EVENT, 2, 1.0),
            (flags::FILL_EVENT, 1, 1.0),
            (flags::FILL_EVENT, 2, 0.6),
            // The emptied order is deleted once, here; its remove adds nothing.
            (flags::CANCEL_ORDER_EVENT, 1, 0.0),
            (flags::MODIFY_ORDER_EVENT, 2, 0.4),
        ];
        assert_eq!(converted(&events), want);
    }

    /// Fills are held back only inside one run: a change of side, another
    /// event or the end of the block writes the depth changes out first.
    #[test]
    fn a_run_of_fills_ends_with_its_side_its_block_or_another_event() {
        let events = [
            add(1, BID, 1000),
            add(2, BID, 999),
            add(3, ASK, 1010),
            add(4, ASK, 1011),
            // Block at t=10: a sell, then a buy.
            fill(10, 1, BID, 1000, 100_000, 0),
            fill(10, 3, ASK, 1010, 100_000, 50_000),
            // Block at t=20: a buy.
            fill(20, 3, ASK, 1010, 50_000, 0),
            // Block at t=30: a buy, an order placed, another buy.
            fill(30, 4, ASK, 1011, 100_000, 70_000),
            ev(30, 5, BID, 998, add(5, BID, 998).kind),
            fill(30, 4, ASK, 1011, 70_000, 0),
        ];
        let want = [
            (flags::ADD_ORDER_EVENT, 1, 1.0),
            (flags::ADD_ORDER_EVENT, 2, 1.0),
            (flags::ADD_ORDER_EVENT, 3, 1.0),
            (flags::ADD_ORDER_EVENT, 4, 1.0),
            (flags::FILL_EVENT, 1, 1.0),
            (flags::CANCEL_ORDER_EVENT, 1, 0.0),
            (flags::FILL_EVENT, 3, 0.5),
            (flags::MODIFY_ORDER_EVENT, 3, 0.5),
            (flags::FILL_EVENT, 3, 0.5),
            (flags::CANCEL_ORDER_EVENT, 3, 0.0),
            (flags::FILL_EVENT, 4, 0.3),
            (flags::MODIFY_ORDER_EVENT, 4, 0.7),
            (flags::ADD_ORDER_EVENT, 5, 1.0),
            (flags::FILL_EVENT, 4, 0.7),
            (flags::CANCEL_ORDER_EVENT, 4, 0.0),
        ];
        assert_eq!(converted(&events), want);
    }
    #[test]
    fn read_npy_says_why_it_rejects_a_file() {
        let event = HbtEvent {
            ev: flags::EXCH_EVENT | flags::BUY_EVENT | flags::ADD_ORDER_EVENT,
            exch_ts: 2,
            local_ts: 3,
            px: 4.5,
            qty: 0.25,
            order_id: 6,
            ival: 0,
            fval: 0.0,
        };
        let mut good = Vec::new();
        write_npy(&mut good, &[event]).unwrap();
        assert_eq!(read_npy(&good), Ok(vec![event]));
        let start = good.len() - RECORD_LEN;

        // Shorter than the fixed ten bytes, with or without the magic.
        for short in [&good[..0], &good[..7], &good[..9]] {
            assert_eq!(read_npy(short).unwrap_err(), "not a version 1.0 .npy file");
        }
        let mut version_2 = good.clone();
        version_2[6] = 2;
        assert_eq!(
            read_npy(&version_2).unwrap_err(),
            "not a version 1.0 .npy file"
        );
        // The header is cut off, at its start and one byte before its end.
        for cut in [10, start - 1] {
            assert_eq!(read_npy(&good[..cut]).unwrap_err(), "bad header");
        }
        // Another record type: the first field is no longer called `ev`.
        let mut other = good.clone();
        let at = other.windows(4).position(|w| w == b"'ev'").unwrap();
        other[at + 1] = b'x';
        assert!(
            read_npy(&other)
                .unwrap_err()
                .starts_with("unexpected descr")
        );
        // One byte of padding less, so the data starts at an odd offset.
        let mut shifted = good.clone();
        shifted.remove(start - 2);
        let header_len = u16::try_from(start - 11).unwrap();
        shifted[8..10].copy_from_slice(&header_len.to_le_bytes());
        assert_eq!(
            read_npy(&shifted).unwrap_err(),
            format!("data starts at {}, not 64-byte aligned", start - 1)
        );
        // A header alone is an empty file, and a cut record is an error.
        assert_eq!(read_npy(&good[..start]), Ok(Vec::new()));
        assert_eq!(
            read_npy(&good[..good.len() - 1]).unwrap_err(),
            "data is not a whole number of records"
        );
    }

    /// An add placed in front of a resting order is written as a plain add
    /// (hftbacktest appends it) and counted with the orders it jumped.
    #[test]
    fn insert_before_is_counted_with_the_orders_it_jumps() {
        let mut start = Book::default();
        for oid in 1..=3 {
            start.apply(&add(oid, BID, 1000)).unwrap();
        }
        // Order 4 goes in front of order 2: it jumps orders 2 and 3.
        let jump = ev(
            5,
            4,
            BID,
            1000,
            EventKind::Add {
                sz: Sz(100_000),
                insert_before: Some(2),
            },
        );
        let mut c = Converter::new(&start, Scale::perp(5), 7);
        let mut out = Vec::new();
        c.push(&[jump], &mut out).unwrap();
        let r = c.finish(&mut out);
        assert_eq!(
            r,
            ExportReport {
                records: 4,
                seeded_orders: 3,
                events: 1,
                insert_before_adds: 1,
                orders_jumped: 2,
            }
        );
        let ids: Vec<u64> = out.iter().map(|e| e.order_id).collect();
        assert_eq!(ids, [1, 2, 3, 4]);
        assert!(out.iter().all(|e| e.local_ts == e.exch_ts + 7));
        assert!(out.iter().all(|e| e.exch_ts == 5), "seed stamped at t0");
        // Same records as the untracked converter.
        assert_eq!(out, convert(&start, &[jump], Scale::perp(5), 7));
    }

    /// Converting in pieces gives the same records as in one go, and the
    /// streaming writer gives a file the reader accepts.
    #[test]
    fn pieces_and_streaming_match_one_go() {
        let events = [
            add(1, BID, 1000),
            add(2, BID, 999),
            fill(10, 1, BID, 1000, 100_000, 0),
            fill(10, 2, BID, 999, 100_000, 40_000),
            filled(10, 1, BID, 1000),
            add(3, ASK, 1010),
        ];
        let whole = convert(&Book::default(), &events, Scale::perp(5), 0);
        for cut in 0..=events.len() {
            let mut c = Converter::new(&Book::default(), Scale::perp(5), 0);
            let mut w = NpyWriter::new(io::Cursor::new(Vec::new())).unwrap();
            let mut out = Vec::new();
            c.push(&events[..cut], &mut out).unwrap();
            w.write(&out).unwrap();
            out.clear();
            c.push(&events[cut..], &mut out).unwrap();
            let r = c.finish(&mut out);
            w.write(&out).unwrap();
            assert_eq!(r.records, whole.len());
            assert_eq!(w.len(), whole.len());
            let bytes = w.finish().unwrap().into_inner();
            assert_eq!(read_npy(&bytes).unwrap(), whole, "cut at {cut}");
        }
    }
}
