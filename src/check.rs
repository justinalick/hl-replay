//! Check a node's output before trusting it (ROADMAP M27, `hyperghost check`).
//!
//! A non-validator node's writers can lose or repeat data without an error:
//! a writer that stalls drops the blocks it missed
//! ([node #154](https://github.com/hyperliquid-dex/node/issues/154)), a crash
//! loop leaves scattered gaps
//! ([node #160](https://github.com/hyperliquid-dex/node/issues/160)), and a
//! restart reloads the node's last saved state and writes the blocks after
//! it again, in the same hourly file
//! ([node #136](https://github.com/hyperliquid-dex/node/issues/136)).
//!
//! [`check`] reads every `--batch-by-block` file under a directory (book
//! diffs, fills, order statuses) once, in hour order, and reports per file
//! and per stream: first and last block, missing blocks, rewinds, repeated
//! blocks, malformed lines, and blocks that one stream has and another
//! lacks. It lists the checkpoints it finds and the replayable windows:
//! block ranges present in every stream, with no conflicting copies, that
//! start right after a checkpoint and end at a later one.
//!
//! # The rewind rule
//!
//! A block that appears more than once (after a rewind, or repeated in
//! place) is compared copy by copy on its `block_time` and its `events`,
//! byte for byte; `local_time`, the time the node wrote the line, is
//! ignored because a rewritten copy has a new one.
//!
//! - Every copy the same: the block is usable. [`WindowReader`] passes the
//!   first copy and drops the rest.
//! - Two copies differ: the block is a conflict. No window contains it,
//!   and [`WindowReader`] fails on it. Nothing is merged.
//! - A repeat whose earlier copy is more than [`HASH_MEMORY`] blocks back
//!   is not compared, and counts as a conflict.
//!
//! A malformed last line of a plain (uncompressed) file with no newline
//! after it is a truncated tail (normal for a file the node is still
//! writing) and is skipped. Any other malformed line makes every block of
//! its file unusable: one with its newline was written whole, and a `.gz`
//! or `.zst` hour is finished before it is compressed.
//!
//! # Limits
//!
//! Checkpoint heights come from file names (the number in the name of a
//! `compute-l4-snapshots` output or an `l4_snapshots` `.parquet` table, or
//! a `periodic_abci_states` file's name);
//! the only contents read here are those of the checkpoint that ends each
//! window, to count the orders resting in it. [`crate::node::verified_replay`]
//! checks the book against them. A window is listed in blocks; whether it
//! replays exactly is only known once it is replayed.

mod clocks;
pub use clocks::{ClockIssue, ClockReport};

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::hash::Hasher;
use std::io::{self, BufRead, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use rustc_hash::{FxHashMap, FxHasher};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::node::{self, NodeError};

/// How many recent blocks per stream keep a copy hash for comparing
/// repeats. A restart rewinds to the node's last saved state, about 10,000
/// blocks back; this covers twenty times that.
pub const HASH_MEMORY: usize = 200_000;

/// At most this many items are listed in each list of the report; counts
/// are always complete.
pub const LIST_LIMIT: usize = 50;

/// One of the node's by-block output streams.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    /// `node_raw_book_diffs_by_block` (`--write-raw-book-diffs`).
    Diffs,
    /// `node_fills_by_block` (`--write-fills`).
    Fills,
    /// `node_order_statuses_by_block` (`--write-order-statuses`).
    Statuses,
}

impl Stream {
    /// All streams, in report order.
    pub const ALL: [Self; 3] = [Self::Diffs, Self::Fills, Self::Statuses];

    /// The stream's name in the report.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Diffs => "diffs",
            Self::Fills => "fills",
            Self::Statuses => "statuses",
        }
    }

    /// Which stream a node file belongs to, from its path.
    #[must_use]
    pub fn of_path(path: &Path) -> Option<Self> {
        let p = path.to_string_lossy();
        if p.contains("raw_book_diffs") {
            Some(Self::Diffs)
        } else if p.contains("order_statuses") {
            Some(Self::Statuses)
        } else if p.contains("node_fills") {
            Some(Self::Fills)
        } else {
            None
        }
    }
}

/// An inclusive block range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Range {
    /// First block.
    pub from: u64,
    /// Last block.
    pub to: u64,
}

impl Range {
    /// Number of blocks. Only the full range `0..=u64::MAX` exceeds the
    /// return type and is capped at `u64::MAX`.
    #[must_use]
    pub fn len(self) -> u64 {
        (self.to - self.from).saturating_add(1)
    }

    /// Always false: a range holds at least one block.
    #[must_use]
    pub fn is_empty(self) -> bool {
        false
    }
}

/// A block number lower than or equal to one already read in the stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Rewind {
    /// File where the earlier block number appeared.
    pub file: String,
    /// One-based line in that file.
    pub line: usize,
    /// Highest block read before it.
    pub after: u64,
    /// The block that followed.
    pub block: u64,
}

/// A line that is not a by-block JSON line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Malformed {
    /// File.
    pub file: String,
    /// One-based line.
    pub line: usize,
    /// The parse error.
    pub error: String,
}

/// One file of one stream (with the node's layout, one hour).
#[derive(Clone, Debug, Default, Serialize)]
pub struct FileReport {
    /// Path as found under the checked directory.
    pub path: String,
    /// `{date}/{hour}` when the path ends that way.
    pub hour: Option<String>,
    /// Non-empty lines.
    pub lines: usize,
    /// First block number in the file.
    pub first_block: Option<u64>,
    /// Last block number in the file.
    pub last_block: Option<u64>,
    /// Block time of the first line, UTC.
    pub first_time: Option<String>,
    /// Block time of the last line, UTC.
    pub last_time: Option<String>,
    /// Blocks skipped between consecutive lines of this file. Repeated
    /// gaps after rewinds can exceed the height space, capped at `u64::MAX`.
    pub missing_inside: u64,
    /// Lines whose block number is not higher than every earlier one.
    pub repeats: u64,
    /// Rewinds that start in this file.
    pub rewinds: usize,
    /// Malformed lines other than a truncated tail.
    pub malformed: usize,
    /// The last line is malformed and has no newline, in a plain file:
    /// cut off mid-write.
    pub truncated_tail: bool,
    /// The file could not be read to its end.
    pub error: Option<String>,
}

/// One stream across all its files.
#[derive(Clone, Debug, Serialize)]
pub struct StreamReport {
    /// Which stream.
    pub stream: Stream,
    /// Files in the order read.
    pub files: Vec<FileReport>,
    /// Lowest block present.
    pub first_block: Option<u64>,
    /// Highest block present.
    pub last_block: Option<u64>,
    /// Distinct blocks present.
    pub blocks: u64,
    /// Ranges between `first_block` and `last_block` that no file has.
    pub missing: Vec<Range>,
    /// Blocks in `missing`, all of them.
    pub missing_blocks: u64,
    /// Rewinds, in file order.
    pub rewinds: Vec<Rewind>,
    /// All rewinds.
    pub rewind_count: usize,
    /// Lines repeating a block already read.
    pub repeats: u64,
    /// Repeated blocks whose copies differ (or could not be compared).
    pub conflicts: Vec<u64>,
    /// All conflicting blocks.
    pub conflict_count: u64,
    /// Malformed lines other than truncated tails.
    pub malformed: Vec<Malformed>,
    /// All malformed lines other than truncated tails.
    pub malformed_count: usize,
    /// Present blocks, merged.
    pub present: Vec<Range>,
}

/// A checkpoint file found under the directory.
#[derive(Clone, Debug, Serialize)]
pub struct CheckpointFile {
    /// Path.
    pub path: String,
    /// Height from the file name: the book after this block.
    pub height: Option<u64>,
    /// `l4` (an L4 book, `compute-l4-snapshots` output) or `abci_state`
    /// (the node's saved state; turn it into an L4 book with
    /// `hl-node compute-l4-snapshots` first).
    pub kind: &'static str,
}

/// A block range that every stream has in full, with no conflicting copy,
/// starting right after a checkpoint and ending at a later one, so that a
/// replay of it is verified ([`crate::node::verified_replay`] requires a
/// checkpoint after the seed).
#[derive(Clone, Debug, Serialize)]
pub struct Window {
    /// First block (`checkpoint + 1`).
    pub from: u64,
    /// Last block: the last checkpoint reachable in order from the seed.
    pub to: u64,
    /// Number of blocks.
    pub blocks: u64,
    /// Block time of `from`, UTC.
    pub from_time: Option<String>,
    /// Block time of `to`, UTC.
    pub to_time: Option<String>,
    /// Height of the checkpoint the window starts from.
    pub checkpoint: u64,
    /// Its file.
    pub checkpoint_path: String,
    /// Its kind (see [`CheckpointFile::kind`]).
    pub checkpoint_kind: &'static str,
    /// Checkpoints after the seed, up to and including `to`: the replay is
    /// checked against each. Never empty.
    pub verify_at: Vec<u64>,
    /// The books in the checkpoint at `to`: of several L4 files at that
    /// height, the first by path alone (a note names the others). `None` if
    /// that checkpoint is not a JSON L4 book or could not be read (a note
    /// then says why).
    pub closing: Option<ClosingBooks>,
}

/// What rests in the checkpoint that ends a [`Window`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ClosingBooks {
    /// Books in the file, one per coin.
    pub books: usize,
    /// Orders resting in all of them.
    pub orders: u64,
}

/// Blocks that some streams have and others lack.
#[derive(Clone, Debug, Serialize)]
pub struct Mismatch {
    /// The blocks.
    pub range: Range,
    /// Streams that have them.
    pub present_in: Vec<Stream>,
    /// Streams that lack them.
    pub missing_in: Vec<Stream>,
}

/// The whole report.
#[derive(Clone, Debug, Serialize)]
pub struct CheckReport {
    /// The directory checked.
    pub root: String,
    /// One entry per stream found.
    pub streams: Vec<StreamReport>,
    /// Streams required for a window: diffs and fills, and statuses if any
    /// status file was found.
    pub required: Vec<Stream>,
    /// Ranges present in some streams and not others (within the span of
    /// all of them).
    pub mismatches: Vec<Mismatch>,
    /// All such ranges.
    pub mismatch_count: usize,
    /// Checkpoints, by height.
    pub checkpoints: Vec<CheckpointFile>,
    /// Usable ranges: in every required stream, no conflicts. Not yet
    /// bounded by a checkpoint.
    pub usable: Vec<Range>,
    /// Replayable windows.
    pub windows: Vec<Window>,
    /// Usable blocks outside replayable windows because of missing
    /// checkpoints or a stream that could not be completely validated.
    pub unverifiable_blocks: u64,
    /// Problems: gaps, conflicts, malformed lines, mismatches, unreadable
    /// files, a missing stream or no window. Zero means clean.
    pub problems: usize,
    /// Notes worth reading even when clean (rewinds that were harmless,
    /// truncated tails).
    pub notes: Vec<String>,
}

#[derive(Deserialize)]
struct Head<'a> {
    #[serde(borrow)]
    block_time: &'a str,
    block_number: u64,
    #[serde(borrow)]
    events: &'a RawValue,
}

/// Parse one by-block line: its block number and a hash of its content
/// (block time and events, not the write time).
fn parse_line(line: &[u8]) -> Result<(u64, u64, &str), String> {
    let h: Head<'_> = serde_json::from_slice(line).map_err(|e| e.to_string())?;
    let hash = content_hash(h.block_time.as_bytes(), h.events.get().as_bytes());
    Ok((h.block_number, hash, h.block_time))
}

/// [`parse_line`]'s hash of a line's block time and events.
pub(crate) fn content_hash(time: &[u8], events: &[u8]) -> u64 {
    let mut hasher = FxHasher::default();
    hasher.write(time);
    hasher.write_u8(0);
    hasher.write(events);
    hasher.finish()
}

/// Hash a diff line already decoded by the latency reader. In the node
/// layout, reuse the raw event bytes without decoding all the events again.
pub(crate) fn diff_content_hash(line: &[u8]) -> Result<u64, String> {
    if let Some((_, time, events)) = fast_parts(line) {
        // An earlier ']' could end the events before another array-valued
        // field. Let serde locate the exact end in that case.
        if memchr::memchr(b']', &events[..events.len() - 1]).is_none() {
            return Ok(content_hash(time, events));
        }
    }
    parse_line(line).map(|(_, hash, _)| hash)
}

/// [`parse_line`]'s block number and hash without parsing the events.
#[cfg(test)]
fn fast_head(line: &[u8]) -> Option<(u64, u64)> {
    let (block, time, events) = fast_parts(line)?;
    Some((block, content_hash(time, events)))
}

/// A line's block number, block time and events without parsing the
/// events, for a line in the node's own layout:
/// `{"local_time":"..","block_time":"..","block_number":N,"events":[..]}`.
/// `None` for anything else, which the caller then parses in full.
/// [`content_hash`] of the two slices is [`parse_line`]'s hash, so the two
/// agree on every line both accept.
///
/// A window read only needs the height of lines outside the window, and
/// the height and hash of copies of window blocks. Validating their events
/// cost about 6.7 s per hour of three-coin book diffs, more than decoding
/// them (3.9 s), and made 0.7.0's longer tail scan (finding N9) slower than
/// 0.6.0's whole read. Hashing reads every byte of the events, so lines
/// outside the window are not hashed either. Every line a reader returns is
/// parsed in full by its consumer, and `check` still validates every line.
fn fast_parts(line: &[u8]) -> Option<(u64, &[u8], &[u8])> {
    const TIME: &[u8] = b"\"block_time\":\"";
    const NUMBER: &[u8] = b",\"block_number\":";
    const EVENTS: &[u8] = b",\"events\":";
    let rest = line.strip_prefix(b"{\"local_time\":\"")?;
    let close = rest.iter().position(|&c| c == b'"' || c == b'\\')?;
    let rest = rest[close..].strip_prefix(b"\",")?;
    let rest = rest.strip_prefix(TIME)?;
    let close = rest.iter().position(|&c| c == b'"' || c == b'\\')?;
    let (time, rest) = rest.split_at(close);
    let rest = rest[1..].strip_prefix(NUMBER)?;
    let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 || digits > 19 || (digits > 1 && rest[0] == b'0') {
        return None;
    }
    let block: u64 = std::str::from_utf8(&rest[..digits]).ok()?.parse().ok()?;
    let rest = rest[digits..].strip_prefix(EVENTS)?;
    let end = rest.trim_ascii_end();
    let events = end.strip_suffix(b"}")?;
    // The events value: an array whose last byte closes it, with nothing
    // after it but the object's closing brace.
    if !(events.first() == Some(&b'[') && events.last() == Some(&b']')) {
        return None;
    }
    Some((block, time, events))
}

fn is_blank(line: &[u8]) -> bool {
    line.iter().all(u8::is_ascii_whitespace)
}

/// Reads lines one ahead, so the last line of a file is known as last.
struct Lines<R> {
    r: R,
    /// The file can still be growing (plain, not compressed), so its last
    /// line can be cut off mid-write.
    may_grow: bool,
    cur: Vec<u8>,
    next: Vec<u8>,
    has_next: bool,
    pending_error: Option<io::Error>,
    line_no: usize,
    next_no: usize,
}

impl<R: BufRead> Lines<R> {
    fn new(r: R, path: &Path) -> Self {
        let name = path.to_string_lossy();
        Self {
            r,
            may_grow: !(name.ends_with(".gz") || name.ends_with(".zst")),
            cur: Vec::new(),
            next: Vec::new(),
            has_next: false,
            pending_error: None,
            line_no: 0,
            next_no: 0,
        }
    }

    fn fill(&mut self) -> io::Result<()> {
        loop {
            self.next.clear();
            let n = self.r.read_until(b'\n', &mut self.next)?;
            if n == 0 {
                self.has_next = false;
                return Ok(());
            }
            self.next_no += 1;
            if !is_blank(&self.next) {
                self.has_next = true;
                return Ok(());
            }
        }
    }

    /// Next non-blank line, its one-based number, and whether it may be
    /// cut off: the last line of a file that can still grow, with no
    /// newline after it. Review finding R1 (2026-12-21): any malformed last
    /// line used to pass as cut off, so a bad record ending a `.zst` hour
    /// was dropped without a word.
    fn advance(&mut self) -> io::Result<Option<(usize, bool)>> {
        if let Some(err) = self.pending_error.take() {
            return Err(err);
        }
        if self.line_no == 0 && !self.has_next {
            self.fill()?;
        }
        if !self.has_next {
            return Ok(None);
        }
        std::mem::swap(&mut self.cur, &mut self.next);
        self.line_no = self.next_no;
        if let Err(err) = self.fill() {
            // Return the complete line before reporting the lookahead error.
            // Only a clean EOF qualifies a malformed line as a truncated tail.
            self.has_next = false;
            self.pending_error = Some(err);
            return Ok(Some((self.line_no, false)));
        }
        let cut = self.may_grow && !self.has_next && self.cur.last() != Some(&b'\n');
        Ok(Some((self.line_no, cut)))
    }
}

/// Copy hashes of the last [`HASH_MEMORY`] blocks.
#[derive(Default)]
struct Recent {
    map: FxHashMap<u64, u64>,
    order: VecDeque<u64>,
}

impl Recent {
    fn get(&self, b: u64) -> Option<u64> {
        self.map.get(&b).copied()
    }

    fn insert(&mut self, b: u64, h: u64) {
        if self.map.insert(b, h).is_none() {
            self.order.push_back(b);
            if self.order.len() > HASH_MEMORY {
                let old = self.order.pop_front().expect("non-empty");
                self.map.remove(&old);
            }
        }
    }
}

/// Block times, kept densely from the first block seen.
#[derive(Default)]
struct Times {
    base: Option<u64>,
    ns: Vec<u64>,
}

impl Times {
    /// Further than this past the first block, times are not kept (a
    /// garbage block number must not allocate gigabytes).
    const SPAN: u64 = 50_000_000;

    fn set(&mut self, b: u64, text: &str) {
        let base = *self.base.get_or_insert(b);
        let Some(i) = b.checked_sub(base).filter(|&i| i < Self::SPAN) else {
            return;
        };
        let i = usize::try_from(i).expect("below SPAN");
        if i >= self.ns.len() {
            self.ns.resize(i + 1, 0);
        }
        if self.ns[i] == 0 {
            self.ns[i] = node::parse_time_ns(text).unwrap_or(0);
        }
    }

    fn get(&self, b: u64) -> Option<String> {
        let i = usize::try_from(b.checked_sub(self.base?)?).ok()?;
        self.ns.get(i).copied().filter(|&t| t != 0).map(fmt_ns)
    }
}

/// `2026-12-16T19:16:30.966Z` from nanoseconds since the epoch.
fn fmt_ns(ns: u64) -> String {
    let secs = ns / 1_000_000_000;
    let ms = (ns / 1_000_000) % 1000;
    let days = i64::try_from(secs / 86_400).expect("u64 seconds / 86400 fits");
    let rem = secs % 86_400;
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{ms:03}Z",
        rem / 3600,
        (rem / 60) % 60,
        rem % 60
    )
}

/// State while reading one stream.
struct StreamScan {
    stream: Stream,
    files: Vec<FileReport>,
    runs: Vec<Range>,
    max: Option<u64>,
    prev: Option<u64>,
    recent: Recent,
    rewinds: Vec<Rewind>,
    rewind_count: usize,
    repeats: u64,
    conflicts: Vec<u64>,
    conflict_count: u64,
    last_conflict: Option<u64>,
    malformed: Vec<Malformed>,
    malformed_count: usize,
    /// Ranges no window may use (conflicts, files with bad lines).
    bad: Vec<Range>,
}

impl StreamScan {
    fn new(stream: Stream) -> Self {
        Self {
            stream,
            files: Vec::new(),
            runs: Vec::new(),
            max: None,
            prev: None,
            recent: Recent::default(),
            rewinds: Vec::new(),
            rewind_count: 0,
            repeats: 0,
            conflicts: Vec::new(),
            conflict_count: 0,
            last_conflict: None,
            malformed: Vec::new(),
            malformed_count: 0,
            bad: Vec::new(),
        }
    }

    fn file(
        &mut self,
        path: &Path,
        shown: &str,
        hour: Option<String>,
        times: &mut Times,
        mut audit: Option<&mut clocks::Audit>,
    ) {
        let mut fr = FileReport {
            path: shown.to_owned(),
            hour,
            ..FileReport::default()
        };
        let mut prev: Option<u64> = None;
        // Rewinds can put either extreme inside the file, not at its ends.
        let (mut low, mut high) = (u64::MAX, 0);
        let result = (|| -> Result<(), NodeError> {
            let mut lines = Lines::new(node::open(path)?, path);
            while let Some((no, last)) = lines.advance()? {
                fr.lines += 1;
                let (b, h, t) = match parse_line(&lines.cur) {
                    Ok(x) => x,
                    Err(e) => {
                        if let Some(audit) = audit.as_deref_mut() {
                            audit.reset();
                        }
                        if last {
                            fr.truncated_tail = true;
                        } else {
                            fr.malformed += 1;
                            self.malformed_count += 1;
                            if self.malformed.len() < LIST_LIMIT {
                                self.malformed.push(Malformed {
                                    file: shown.to_owned(),
                                    line: no,
                                    error: e,
                                });
                            }
                        }
                        continue;
                    }
                };
                if let Some(audit) = audit.as_deref_mut() {
                    audit.observe(b, t, shown, no);
                }
                times.set(b, t);
                low = low.min(b);
                high = high.max(b);
                if fr.first_block.is_none() {
                    fr.first_block = Some(b);
                    fr.first_time = Some(t.to_owned());
                }
                fr.last_block = Some(b);
                fr.last_time = Some(t.to_owned());
                if let Some(p) = prev {
                    let gap = b.saturating_sub(p).saturating_sub(1);
                    fr.missing_inside = fr.missing_inside.saturating_add(gap);
                }
                prev = Some(b);
                self.line(b, h, shown, no, &mut fr);
            }
            Ok(())
        })();
        if let Err(e) = result {
            if let Some(audit) = audit {
                audit.reset();
            }
            fr.error = Some(e.to_string());
        }
        if fr.malformed > 0 || fr.error.is_some() {
            // Which blocks a bad line held is unknown: the whole file's
            // span is unusable.
            if low <= high {
                self.bad.push(Range {
                    from: low,
                    to: high,
                });
            }
        }
        self.files.push(fr);
    }

    fn line(&mut self, b: u64, h: u64, file: &str, no: usize, fr: &mut FileReport) {
        self.line_inner(b, h, file, no, fr);
        self.prev = Some(b);
    }

    fn line_inner(&mut self, b: u64, h: u64, file: &str, no: usize, fr: &mut FileReport) {
        match self.max {
            Some(m) if b <= m => {
                // At or below the top: a rewind if the writer went back
                // from the previous line, also when that line was itself
                // below the top (a second restart before catching up).
                if self.prev.is_some_and(|p| b <= p) {
                    self.rewind_count += 1;
                    fr.rewinds += 1;
                    if self.rewinds.len() < LIST_LIMIT {
                        self.rewinds.push(Rewind {
                            file: file.to_owned(),
                            line: no,
                            after: m,
                            block: b,
                        });
                    }
                }
                // A repeat only if the block was read before: one written
                // late, into a gap, has no earlier copy.
                let seen = match self.recent.get(b) {
                    Some(old) if old == h => true,
                    Some(_) => {
                        self.conflict(b);
                        true
                    }
                    None => {
                        // Not seen, or too old to compare.
                        let old = self.runs.iter().any(|r| r.from <= b && b <= r.to);
                        if old {
                            self.conflict(b);
                        } else {
                            self.recent.insert(b, h);
                        }
                        old
                    }
                };
                if seen {
                    self.repeats += 1;
                    fr.repeats += 1;
                }
                self.push_run(b);
            }
            _ => {
                self.max = Some(b);
                self.recent.insert(b, h);
                self.push_run(b);
            }
        }
    }

    fn conflict(&mut self, b: u64) {
        if self.last_conflict == Some(b) {
            return;
        }
        self.last_conflict = Some(b);
        self.conflict_count += 1;
        if self.conflicts.len() < LIST_LIMIT {
            self.conflicts.push(b);
        }
        self.bad.push(Range { from: b, to: b });
    }

    fn push_run(&mut self, b: u64) {
        match self.runs.last_mut() {
            Some(r) if r.to.checked_add(1) == Some(b) => r.to = b,
            Some(r) if r.from <= b && b <= r.to => {}
            _ => self.runs.push(Range { from: b, to: b }),
        }
    }

    fn finish(self) -> (StreamReport, Vec<Range>) {
        let present = merge(self.runs);
        let first = present.first().map(|r| r.from);
        let last = present.last().map(|r| r.to);
        let mut missing: Vec<Range> = Vec::new();
        for w in present.windows(2) {
            missing.push(Range {
                from: w[0].to + 1,
                to: w[1].from - 1,
            });
        }
        let missing_blocks = missing.iter().map(|r| r.len()).sum();
        let blocks = present.iter().map(|r| r.len()).sum();
        let bad = merge(self.bad);
        missing.truncate(LIST_LIMIT);
        (
            StreamReport {
                stream: self.stream,
                files: self.files,
                first_block: first,
                last_block: last,
                blocks,
                missing,
                missing_blocks,
                rewinds: self.rewinds,
                rewind_count: self.rewind_count,
                repeats: self.repeats,
                conflicts: self.conflicts,
                conflict_count: self.conflict_count,
                malformed: self.malformed,
                malformed_count: self.malformed_count,
                present,
            },
            bad,
        )
    }
}

/// Sort and merge touching or overlapping ranges.
fn merge(mut v: Vec<Range>) -> Vec<Range> {
    v.sort_by_key(|r| (r.from, r.to));
    let mut out: Vec<Range> = Vec::with_capacity(v.len());
    for r in v {
        match out.last_mut() {
            Some(l) if r.from <= l.to.saturating_add(1) => l.to = l.to.max(r.to),
            _ => out.push(r),
        }
    }
    out
}

fn intersect(a: &[Range], b: &[Range]) -> Vec<Range> {
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() && j < b.len() {
        let from = a[i].from.max(b[j].from);
        let to = a[i].to.min(b[j].to);
        if from <= to {
            out.push(Range { from, to });
        }
        if a[i].to < b[j].to {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

fn subtract(a: &[Range], bad: &[Range]) -> Vec<Range> {
    let mut out = Vec::new();
    'ranges: for &r in a {
        let mut from = r.from;
        for x in bad {
            if x.to < from || x.from > r.to {
                continue;
            }
            if x.from > from {
                out.push(Range {
                    from,
                    to: x.from - 1,
                });
            }
            if x.to >= r.to {
                continue 'ranges;
            }
            from = x.to + 1;
        }
        out.push(Range { from, to: r.to });
    }
    out
}

fn contains(v: &[Range], b: u64) -> bool {
    let i = v.partition_point(|r| r.to < b);
    v.get(i).is_some_and(|r| r.from <= b)
}

/// `{date}/{hour}` from a node path ending `.../20261216/19` (any
/// extension on the hour).
fn hour_of(path: &Path) -> Option<(u32, u32, String)> {
    let hour = path.file_name()?.to_str()?;
    let hour = hour.split('.').next()?;
    let date = path.parent()?.file_name()?.to_str()?;
    if date.len() != 8 || !date.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let h: u32 = hour.parse().ok().filter(|&h| h < 24)?;
    Some((date.parse().ok()?, h, format!("{date}/{hour}")))
}

/// The last run of at least six digits in a file name.
fn height_in_name(path: &Path) -> Option<u64> {
    crate::source::height_in_name(path)
}

fn checkpoint_kind(path: &Path) -> Option<&'static str> {
    let p = path.to_string_lossy();
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    let ext = |e: &str| path.extension().is_some_and(|x| x.eq_ignore_ascii_case(e));
    if p.contains("periodic_abci_states") || ext("rmp") {
        Some("abci_state")
    } else if name.contains("checkpoint")
        || name.contains("l4_snapshot")
        || name.contains("l4snapshot")
        || (ext("parquet") && p.contains("l4_snapshot"))
    {
        Some("l4")
    } else {
        None
    }
}

// A stream-like parent of the data root must not classify every file
// below it. Inside hourly layouts only numeric hour files carry blocks.
fn stream_under(root: &Path, path: &Path) -> Option<Stream> {
    let relative = path.strip_prefix(root).ok()?;
    // A caller may point directly at a stream, day, or hour file.
    if crate::source::hour_number(path).is_some() {
        let hourly = path.ancestors().nth(2);
        if let Some(dir) = hourly.filter(|p| p.ends_with("hourly")) {
            return Stream::of_path(Path::new(dir.parent()?.file_name()?));
        }
    }
    let name = Path::new(path.file_name()?);
    if relative.as_os_str().is_empty() {
        return Stream::of_path(name);
    }
    if relative.components().any(|c| c.as_os_str() == "hourly")
        && crate::source::hour_number(name).is_none()
    {
        return Stream::of_path(name);
    }
    Stream::of_path(relative)
}

fn stream_directory(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    matches!(
        name.strip_suffix("_by_block").unwrap_or(name),
        "node_raw_book_diffs" | "node_fills" | "node_order_statuses"
    )
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    walk_under(dir, dir, out)
}

fn walk_under(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        let path = entry.path();
        if ft.is_dir() {
            walk_under(root, &path, out)?;
        } else if ft.is_file() {
            out.push(path);
        } else if ft.is_symlink() {
            // Match NodeDir's fixed-depth stream/hourly/day discovery.
            // Never recurse through arbitrary directory links.
            let relative = path.strip_prefix(root).expect("descendant of root");
            let depth = relative.components().count();
            let hourly =
                |p: &Path| p.ends_with("hourly") && p.parent().is_some_and(stream_directory);
            let layout_dir = (depth == 1 && stream_directory(&path))
                || (depth <= 2 && hourly(&path))
                || (depth <= 3 && path.parent().is_some_and(hourly));
            match path.metadata() {
                Ok(meta) if meta.is_file() => out.push(path),
                Ok(meta) if meta.is_dir() && layout_dir => walk_under(root, &path, out)?,
                // A broken stream/day link makes discovery incomplete. A broken
                // hour is an individual unreadable file in the checker report.
                Err(err) if layout_dir => return Err(err),
                Err(_) if crate::source::hour_number(&path).is_some() => out.push(path),
                _ => {}
            }
        }
    }
    Ok(())
}

/// The files [`check_with`] reads under `root` (or the one file `root`
/// names) and `checkpoints`: each stream's by-block files in hour order,
/// and the checkpoint files with their height and kind
/// ([`CheckpointFile::kind`]), lowest height first.
#[derive(Clone, Debug, Default)]
pub struct Found {
    /// Diff files, in hour order.
    pub diffs: Vec<PathBuf>,
    /// Fill files, in hour order.
    pub fills: Vec<PathBuf>,
    /// Order status files, in hour order.
    pub statuses: Vec<PathBuf>,
    /// `(height from the name, kind, path)`, by height.
    pub checkpoints: Vec<(Option<u64>, &'static str, PathBuf)>,
}

impl Found {
    /// The files of one stream.
    #[must_use]
    pub fn stream(&self, s: Stream) -> &[PathBuf] {
        match s {
            Stream::Diffs => &self.diffs,
            Stream::Fills => &self.fills,
            Stream::Statuses => &self.statuses,
        }
    }
}

/// List the files [`check_with`] would read, without reading them.
///
/// # Errors
///
/// Returns the I/O error if a directory cannot be listed.
pub fn find(root: impl AsRef<Path>, checkpoints: Option<&Path>) -> io::Result<Found> {
    let root = root.as_ref();
    let mut paths = Vec::new();
    if root.is_file() {
        paths.push(root.to_path_buf());
    } else {
        walk(root, &mut paths)?;
    }
    let mut extra = Vec::new();
    if let Some(dir) = checkpoints {
        walk(dir, &mut extra)?;
    }
    let mut found = Found::default();
    let mut by_stream: [Vec<(u32, u32, PathBuf)>; 3] = Default::default();
    for p in paths {
        if let Some(kind) = checkpoint_kind(&p) {
            found.checkpoints.push((height_in_name(&p), kind, p));
        } else if let Some(s) = stream_under(root, &p) {
            let (d, h, _) = hour_of(&p).unwrap_or((u32::MAX, 0, String::new()));
            by_stream[s as usize].push((d, h, p));
        }
    }
    for p in extra {
        if !found.checkpoints.iter().any(|c| c.2 == p) {
            let kind = checkpoint_kind(&p).unwrap_or("l4");
            found.checkpoints.push((height_in_name(&p), kind, p));
        }
    }
    found
        .checkpoints
        .sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
    let [mut d, mut f, mut s] = by_stream;
    for v in [&mut d, &mut f, &mut s] {
        v.sort();
    }
    let paths = |v: Vec<(u32, u32, PathBuf)>| v.into_iter().map(|x| x.2).collect();
    found.diffs = paths(d);
    found.fills = paths(f);
    found.statuses = paths(s);
    Ok(found)
}

/// Check every by-block node file and checkpoint under `root` (or the one
/// file `root` names).
///
/// # Errors
///
/// Returns the I/O error if `root` cannot be listed. Unreadable or
/// malformed files are reported, not returned as errors.
pub fn check(root: impl AsRef<Path>) -> io::Result<CheckReport> {
    check_with(root, None)
}

/// [`check`], with L4 checkpoints also taken from `checkpoints`: a
/// directory whose every file is an L4 book named by its height, as
/// [`crate::source::NodeDir`] reads it.
///
/// # Errors
///
/// As [`check`], and if `checkpoints` cannot be listed.
pub fn check_with(root: impl AsRef<Path>, checkpoints: Option<&Path>) -> io::Result<CheckReport> {
    scan(root.as_ref(), checkpoints, false).map(|(report, _)| report)
}

/// Coverage and optional clock observations from the same pass over node data.
#[derive(Clone, Debug, Serialize)]
pub struct ClockCheck {
    /// Standard coverage and window report.
    #[serde(flatten)]
    pub report: CheckReport,
    /// Clock observations for each stream found, in report order.
    pub clocks: Vec<ClockReport>,
}

/// Like [`check_with`], with per-stream clock diagnostics in file order.
/// The additional observations do not affect coverage or window selection.
///
/// # Errors
///
/// As [`check_with`].
pub fn check_with_clocks(
    root: impl AsRef<Path>,
    checkpoints: Option<&Path>,
) -> io::Result<ClockCheck> {
    scan(root.as_ref(), checkpoints, true).map(|(report, clocks)| ClockCheck { report, clocks })
}

fn scan(
    root: &Path,
    checkpoints: Option<&Path>,
    clocks: bool,
) -> io::Result<(CheckReport, Vec<ClockReport>)> {
    let mut extra = Vec::new();
    if let Some(dir) = checkpoints {
        walk(dir, &mut extra)?;
    }
    let mut paths = Vec::new();
    if root.is_file() {
        paths.push(root.to_path_buf());
    } else {
        walk(root, &mut paths)?;
    }
    let shown = |p: &Path| -> String {
        p.strip_prefix(root)
            .ok()
            .filter(|s| !s.as_os_str().is_empty())
            .unwrap_or(p)
            .to_string_lossy()
            .into_owned()
    };

    // Each checkpoint with the file it is: the path shown does not always
    // open it.
    let mut checkpoints: Vec<(CheckpointFile, PathBuf)> = Vec::new();
    let mut by_stream: [Vec<(u32, u32, String, PathBuf)>; 3] = Default::default();
    for p in paths {
        if let Some(kind) = checkpoint_kind(&p) {
            let file = CheckpointFile {
                path: shown(&p),
                height: height_in_name(&p),
                kind,
            };
            checkpoints.push((file, p));
        } else if let Some(s) = stream_under(root, &p) {
            let (d, h, _) = hour_of(&p).unwrap_or((u32::MAX, 0, String::new()));
            by_stream[s as usize].push((d, h, shown(&p), p));
        }
    }
    for p in extra {
        if !checkpoints
            .iter()
            .any(|(c, _)| c.path == p.to_string_lossy())
        {
            let file = CheckpointFile {
                path: p.to_string_lossy().into_owned(),
                height: height_in_name(&p),
                kind: "l4",
            };
            checkpoints.push((file, p));
        }
    }
    checkpoints.sort_by(|(a, _), (b, _)| a.height.cmp(&b.height).then_with(|| a.path.cmp(&b.path)));
    let (checkpoints, files): (Vec<_>, Vec<_>) = checkpoints.into_iter().unzip();

    let mut times = Times::default();
    let mut reports = Vec::new();
    let mut streams = Vec::new();
    let mut bad_all = Vec::new();
    let mut ordered = Vec::new();
    for s in Stream::ALL {
        let files = &mut by_stream[s as usize];
        if files.is_empty() {
            continue;
        }
        files.sort();
        let mut scan = StreamScan::new(s);
        let mut audit = clocks.then(|| clocks::Audit::new(s));
        for (_, _, name, p) in files.iter() {
            scan.file(p, name, hour_of(p).map(|h| h.2), &mut times, audit.as_mut());
        }
        if let Some(audit) = audit {
            reports.push(audit.finish());
        }
        ordered.push(ordered_ends(&scan.runs));
        let (rep, bad) = scan.finish();
        bad_all.extend(bad);
        streams.push(rep);
    }
    let mut report = assemble(root, streams, &bad_all, checkpoints, &times, &ordered);
    count_closing_books(&files, &mut report);
    Ok((report, reports))
}

/// Count the orders resting in the checkpoint that ends each window.
/// `files` are the files of `report.checkpoints`, in its order. Of several
/// L4 files at one height (one per coin, say), only the first is read, so
/// no coin is counted twice; a note names the rest.
fn count_closing_books(files: &[PathBuf], report: &mut CheckReport) {
    for w in &mut report.windows {
        let mut at = report
            .checkpoints
            .iter()
            .zip(files)
            .filter(|(c, _)| c.height == Some(w.to) && c.kind == "l4")
            .filter(|(c, _)| !c.path.to_lowercase().ends_with(".parquet"));
        let Some((c, file)) = at.next() else {
            continue;
        };
        match crate::node::count_resting(file, w.to) {
            Ok(books) => {
                w.closing = Some(ClosingBooks {
                    books: books.len(),
                    orders: books.iter().map(|b| b.1).sum(),
                });
            }
            Err(e) => report.notes.push(format!(
                "{}: the orders resting at {} were not counted: {e}",
                c.path, w.to
            )),
        }
        // A file under the data and in `--checkpoints` can be listed twice,
        // by two paths: it is one file, and it was read.
        let whole = |f: &Path| f.canonicalize().unwrap_or_else(|_| f.to_path_buf());
        let read = whole(file);
        let rest: Vec<&str> = at
            .filter(|(_, f)| whole(f) != read)
            .map(|(c, _)| c.path.as_str())
            .collect();
        if !rest.is_empty() {
            report.notes.push(format!(
                "{}: the only checkpoint read for the orders resting at {}; not counted: {}",
                c.path,
                w.to,
                rest.join(", ")
            ));
        }
    }
}

/// Ranges, within the span every stream covers, that some streams have and
/// others lack; the first [`LIST_LIMIT`] and the count.
fn mismatches(streams: &[StreamReport], found: &[Stream]) -> (Vec<Mismatch>, usize) {
    let mut mismatches: Vec<Mismatch> = Vec::new();
    let mut mismatch_count = 0;
    // Mismatches: within the overall span, ranges some streams have and
    // others lack.
    if streams.len() > 1 {
        let lo = streams.iter().filter_map(|s| s.first_block).max();
        let hi = streams.iter().filter_map(|s| s.last_block).min();
        if let (Some(lo), Some(hi)) = (lo, hi) {
            if lo > hi {
                return (mismatches, 0);
            }
            // Store segment starts only. The inclusive end may be u64::MAX.
            let mut cuts = vec![lo];
            for s in streams {
                for r in &s.present {
                    if r.from > lo && r.from <= hi {
                        cuts.push(r.from);
                    }
                    if r.to >= lo && r.to < hi {
                        cuts.push(r.to + 1);
                    }
                }
            }
            cuts.sort_unstable();
            cuts.dedup();
            for (i, &a) in cuts.iter().enumerate() {
                let z = cuts.get(i + 1).map_or(hi, |&next| next - 1);
                let present_in: Vec<Stream> = streams
                    .iter()
                    .filter(|s| contains(&s.present, a))
                    .map(|s| s.stream)
                    .collect();
                if present_in.is_empty() || present_in.len() == streams.len() {
                    continue;
                }
                let missing_in = found
                    .iter()
                    .copied()
                    .filter(|s| !present_in.contains(s))
                    .collect();
                // Merge with the previous entry when the same streams.
                if let Some(last) = mismatches.last_mut() {
                    let last: &mut Mismatch = last;
                    if last.range.to + 1 == a && last.present_in == present_in {
                        last.range.to = z;
                        continue;
                    }
                }
                mismatch_count += 1;
                mismatches.push(Mismatch {
                    range: Range { from: a, to: z },
                    present_in,
                    missing_in,
                });
            }
        }
    }
    mismatches.truncate(LIST_LIMIT);
    (mismatches, mismatch_count)
}

/// For each present starting block, how far could [`WindowReader`] get?
/// Store reachability by run. Prepending a run
/// a..=b makes every start within it reach b, then whatever was already
/// reachable from b+1. Earlier starts cannot use this prepended run.
fn ordered_ends(runs: &[Range]) -> BTreeMap<u64, u64> {
    let mut ends = BTreeMap::new();
    for &Range { from, to } in runs.iter().rev() {
        let end = ends
            .range(..=to.saturating_add(1))
            .next_back()
            .map_or(to, |(_, &last)| to.max(last));
        while let Some((&key, _)) = ends.range(from..=to).next() {
            ends.remove(&key);
        }
        ends.insert(from, end);
    }
    ends
}

/// Extend each window to the furthest reachable checkpoint. If the
/// next interval is out of order, try again from a fresh checkpoint.
fn windows(
    usable: &[Range],
    checkpoints: &[CheckpointFile],
    times: &Times,
    ordered: &[BTreeMap<u64, u64>],
    notes: &mut Vec<String>,
) -> (Vec<Window>, u64) {
    let mut windows = Vec::new();
    let mut unanchored = 0;
    let mut reversals = 0;
    for r in usable {
        unanchored += r.len();
        let lo = checkpoints.partition_point(|c| c.height < Some(r.from.saturating_sub(1)));
        let hi = checkpoints.partition_point(|c| c.height <= Some(r.to));
        let mut seeds = &checkpoints[lo..hi];
        while let Some(seed) = seeds.first() {
            let h = seed.height.expect("filtered");
            if h == r.to {
                break;
            }
            let same = seeds.partition_point(|c| c.height == Some(h));
            let c = seeds[..same]
                .iter()
                .find(|c| c.kind == "l4")
                .unwrap_or(seed);
            let end = ordered
                .iter()
                .filter_map(|ends| ends.range(..=h + 1).next_back().map(|(_, &last)| last))
                .min()
                .unwrap_or(r.to);
            let stop = seeds.partition_point(|c| c.height <= Some(end));
            if stop < seeds.len() {
                reversals += 1;
            }
            if stop == same {
                seeds = &seeds[same..];
                continue;
            }
            let mut verify_at: Vec<_> = seeds[same..stop].iter().filter_map(|c| c.height).collect();
            verify_at.dedup();
            let to = *verify_at.last().expect("at least one closing checkpoint");
            unanchored -= to - h;
            windows.push(Window {
                from: h + 1,
                to,
                blocks: to - h,
                from_time: times.get(h + 1),
                to_time: times.get(to),
                checkpoint: h,
                checkpoint_path: c.path.clone(),
                checkpoint_kind: c.kind,
                verify_at,
                closing: None,
            });
            seeds = &seeds[seeds.partition_point(|c| c.height < Some(to))..];
        }
    }
    if reversals > 0 {
        notes.push(format!("{reversals} checkpoint start(s) cannot reach all later checkpoints in the usable range in file order"));
    }
    (windows, unanchored)
}

fn assemble(
    root: &Path,
    streams: Vec<StreamReport>,
    bad: &[Range],
    checkpoints: Vec<CheckpointFile>,
    times: &Times,
    ordered: &[BTreeMap<u64, u64>],
) -> CheckReport {
    let found: Vec<Stream> = streams.iter().map(|s| s.stream).collect();
    let mut required = vec![Stream::Diffs, Stream::Fills];
    if found.contains(&Stream::Statuses) {
        required.push(Stream::Statuses);
    }
    let mut problems = 0;
    let mut notes = Vec::new();
    for r in &required {
        if !found.contains(r) {
            problems += 1;
            notes.push(format!(
                "no {} files found: no window is possible",
                r.name()
            ));
        }
    }
    if !found.contains(&Stream::Statuses) {
        notes.push(
            "no order status files: windows use diffs and fills only (times in force are guessed)"
                .to_owned(),
        );
    }

    // Usable: in every required stream, minus bad ranges.
    let bad = merge(bad.to_vec());
    let mut usable: Option<Vec<Range>> = None;
    for s in &streams {
        if required.contains(&s.stream) {
            usable = Some(match usable {
                None => s.present.clone(),
                Some(u) => intersect(&u, &s.present),
            });
        }
    }
    let usable = if required.iter().all(|r| found.contains(r)) {
        subtract(&usable.unwrap_or_default(), &bad)
    } else {
        Vec::new()
    };

    let (mismatches, mismatch_count) = mismatches(&streams, &found);

    // WindowReader checks all hours for rewinds, even outside a requested
    // range. An unreadable file might not yield any heights at all.
    let damaged = streams
        .iter()
        .any(|s| s.malformed_count > 0 || s.files.iter().any(|f| f.error.is_some()));
    let (windows, unanchored) = if damaged {
        notes.push(
            "no replayable windows: replay scans all hours, including unreadable files and malformed interior lines"
                .to_owned(),
        );
        (Vec::new(), usable.iter().map(|r| r.len()).sum())
    } else {
        windows(&usable, &checkpoints, times, ordered, &mut notes)
    };

    for s in &streams {
        problems += s.missing.len().max(usize::from(s.missing_blocks > 0));
        problems += usize::try_from(s.conflict_count).unwrap_or(usize::MAX);
        problems += s.malformed_count;
        problems += s.files.iter().filter(|f| f.error.is_some()).count();
        if s.rewind_count > 0 && s.repeats > 0 && s.conflict_count == 0 {
            notes.push(format!(
                "{}: {} rewind(s); every repeated block matched its earlier copy",
                s.stream.name(),
                s.rewind_count
            ));
        }
        let tails = s.files.iter().filter(|f| f.truncated_tail).count();
        if tails > 0 {
            notes.push(format!(
                "{}: {tails} file(s) end in a cut-off line (normal while the node is writing); skipped",
                s.stream.name()
            ));
        }
    }
    problems += mismatch_count;
    if windows.is_empty() {
        problems += 1;
        if checkpoints.iter().all(|c| c.height.is_none()) {
            notes.push(
                "no checkpoint with a height in its file name: no window can start".to_owned(),
            );
        }
    }
    for c in &checkpoints {
        if c.height.is_none() {
            notes.push(format!(
                "{}: no height in the file name; name it by its height",
                c.path
            ));
        }
    }

    CheckReport {
        root: root.to_string_lossy().into_owned(),
        streams,
        required,
        mismatches,
        mismatch_count,
        checkpoints,
        usable,
        windows,
        unverifiable_blocks: unanchored,
        problems,
        notes,
    }
}

impl CheckReport {
    /// The report as plain text, for a terminal.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut o = String::new();
        let _ = writeln!(o, "hyperghost check {}", self.root);
        for s in &self.streams {
            let span = match (s.first_block, s.last_block) {
                (Some(a), Some(z)) => format!("blocks {a}..={z}"),
                _ => "no readable lines".to_owned(),
            };
            let _ = writeln!(
                o,
                "\n{} ({} file(s), {span}, {} present)",
                s.stream.name(),
                s.files.len(),
                s.blocks
            );
            for f in &s.files {
                let label = f.hour.as_deref().unwrap_or(&f.path);
                let span = match (f.first_block, f.last_block) {
                    (Some(a), Some(z)) => format!("{a}..{z}"),
                    _ => "-".to_owned(),
                };
                let mut flags = Vec::new();
                if f.missing_inside > 0 {
                    flags.push(format!("{} skipped", f.missing_inside));
                }
                if f.rewinds > 0 {
                    flags.push(format!("{} rewind(s), {} repeated", f.rewinds, f.repeats));
                } else if f.repeats > 0 {
                    flags.push(format!("{} repeated", f.repeats));
                }
                if f.malformed > 0 {
                    flags.push(format!("{} malformed", f.malformed));
                }
                if f.truncated_tail {
                    flags.push("cut-off last line".to_owned());
                }
                if let Some(e) = &f.error {
                    flags.push(format!("unreadable: {e}"));
                }
                let flags = if flags.is_empty() {
                    "ok".to_owned()
                } else {
                    flags.join(", ")
                };
                let _ = writeln!(o, "  {label:<16} {:>7} lines  {span:<23} {flags}", f.lines);
            }
            for m in &s.missing {
                let _ = writeln!(o, "  MISSING  {}..={} ({} blocks)", m.from, m.to, m.len());
            }
            for r in &s.rewinds {
                let _ = writeln!(
                    o,
                    "  REWIND   {} line {}: block {} after {}",
                    r.file, r.line, r.block, r.after
                );
            }
            for b in &s.conflicts {
                let _ = writeln!(
                    o,
                    "  CONFLICT block {b}: copies differ or could not be compared"
                );
            }
            for m in &s.malformed {
                let _ = writeln!(o, "  MALFORMED {} line {}: {}", m.file, m.line, m.error);
            }
        }
        self.tail_text(&mut o);
        o
    }

    fn tail_text(&self, o: &mut String) {
        if !self.mismatches.is_empty() {
            let _ = writeln!(o, "\nstreams disagree:");
            for m in &self.mismatches {
                let names = |v: &[Stream]| v.iter().map(|s| s.name()).collect::<Vec<_>>().join(",");
                let _ = writeln!(
                    o,
                    "  {}..={} ({} blocks) in {} but not {}",
                    m.range.from,
                    m.range.to,
                    m.range.len(),
                    names(&m.present_in),
                    names(&m.missing_in)
                );
            }
        }
        let _ = writeln!(o, "\ncheckpoints:");
        if self.checkpoints.is_empty() {
            let _ = writeln!(o, "  none found");
        }
        for c in &self.checkpoints {
            let h = c.height.map_or("?".to_owned(), |h| h.to_string());
            let _ = writeln!(o, "  {h:>12}  {:<10} {}", c.kind, c.path);
        }
        let _ = writeln!(o, "\nusable (in every stream, no conflict):");
        if self.usable.is_empty() {
            let _ = writeln!(o, "  none");
        }
        for r in self.usable.iter().take(LIST_LIMIT) {
            let _ = writeln!(o, "  blocks {}..={} ({} blocks)", r.from, r.to, r.len());
        }
        let _ = writeln!(o, "\nreplayable windows:");
        if self.windows.is_empty() {
            let _ = writeln!(o, "  none");
        }
        for w in &self.windows {
            let _ = writeln!(
                o,
                "  blocks {}..={} ({} blocks, {} to {}) from checkpoint {}{}{}",
                w.from,
                w.to,
                w.blocks,
                w.from_time.as_deref().unwrap_or("?"),
                w.to_time.as_deref().unwrap_or("?"),
                w.checkpoint,
                if w.verify_at.is_empty() {
                    String::new()
                } else {
                    format!(
                        ", verify at {}",
                        w.verify_at
                            .iter()
                            .map(u64::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                },
                w.closing.map_or_else(String::new, |c| {
                    let books = if c.books == 1 {
                        String::new()
                    } else {
                        format!(" in {} books", c.books)
                    };
                    let orders = if c.orders == 1 {
                        "order rests"
                    } else {
                        "orders rest"
                    };
                    format!("; {} {orders} at {}{books}", c.orders, w.to)
                })
            );
        }
        if self.unverifiable_blocks > 0 {
            let _ = writeln!(
                o,
                "  ({} usable blocks are outside every replayable window)",
                self.unverifiable_blocks
            );
        }
        for n in &self.notes {
            let _ = writeln!(o, "note: {n}");
        }
        let _ = writeln!(
            o,
            "\n{}",
            if self.problems == 0 {
                "clean".to_owned()
            } else {
                format!("{} problem(s)", self.problems)
            }
        );
    }
}

/// Files a [`WindowReader`] reads ahead of the one whose lines it is
/// passing. A narrow window in an hourly directory is three files a stream
/// (its hour and one neighbour each side), most of them outside the window
/// and read only for conflicting copies: read together, they cost the time
/// of the largest and not of their sum.
const READ_AHEAD: usize = 2;

/// Batches a reading thread may finish before the reader takes one. With
/// [`BATCH_BYTES`], it bounds what a file's window lines hold in memory
/// while the reader is busy with an earlier file.
const BATCHES_AHEAD: usize = 4;

/// The window lines a reading thread passes at a time, in bytes; a longer
/// line is passed alone.
const BATCH_BYTES: usize = 1 << 18;

/// One line of a block in `from..=scan_to`.
struct Hit {
    /// One-based line number in its file.
    no: usize,
    block: u64,
    hash: u64,
    /// The line in [`Batch::bytes`].
    start: usize,
    end: usize,
}

/// Consecutive window lines of one file.
#[derive(Default)]
struct Batch {
    bytes: Vec<u8>,
    hits: Vec<Hit>,
}

/// What a reading thread sends, in file order.
enum Scanned {
    Batch(Batch),
    /// The file was read to its end: the highest block on any of its
    /// lines, in the window or not.
    End(Option<u64>),
    /// The error at this point of the file; nothing follows it.
    Failed(io::Error),
}

/// A file being read by its own thread.
struct Scan {
    rx: Receiver<Scanned>,
    file: String,
}

/// Read `path` to its end, sending every line of a block in `from..=to`
/// in order, and return the highest block on any line. Every line is read
/// for its block number, so a copy of a window block anywhere in the file
/// is sent; only window lines are hashed. Stops early, with no error, when
/// the reader is gone.
fn scan_file(
    path: &Path,
    from: u64,
    to: u64,
    tx: &SyncSender<Scanned>,
    cancel: &AtomicBool,
) -> io::Result<Option<u64>> {
    // Window lines read before an error are sent before it: the reader
    // passes and checks them first, as when it read the file itself.
    let mut batch = Batch::default();
    let end = scan_lines(path, from, to, tx, cancel, &mut batch);
    if !batch.hits.is_empty() {
        let _ = tx.send(Scanned::Batch(batch));
    }
    end
}

/// [`scan_file`], leaving the lines not yet sent in `batch`.
fn scan_lines(
    path: &Path,
    from: u64,
    to: u64,
    tx: &SyncSender<Scanned>,
    cancel: &AtomicBool,
    batch: &mut Batch,
) -> io::Result<Option<u64>> {
    let file = path.to_string_lossy();
    let mut lines = Lines::new(
        node::open(path).map_err(|e| io::Error::other(e.to_string()))?,
        path,
    );
    let mut high = None;
    while let Some((no, last)) = lines.advance()? {
        if no % 4096 == 0 && cancel.load(Ordering::Relaxed) {
            break;
        }
        let line = &lines.cur;
        // The last line of each file is parsed in full: it is the one a
        // cut-off write or a truncated hour leaves damaged.
        let fast = if last { None } else { fast_parts(line) };
        let (b, h) = match fast {
            Some((b, time, events)) => (
                b,
                (from..=to).contains(&b).then(|| content_hash(time, events)),
            ),
            None => match parse_line(line) {
                Ok((b, h, _)) => (b, Some(h)),
                Err(_) if last => continue,
                Err(e) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("{file}: line {no}: {e}"),
                    ));
                }
            },
        };
        high = high.max(Some(b));
        let Some(hash) = h.filter(|_| (from..=to).contains(&b)) else {
            continue;
        };
        let full = !batch.hits.is_empty() && batch.bytes.len() + line.len() > BATCH_BYTES;
        if full {
            if tx.send(Scanned::Batch(std::mem::take(batch))).is_err() {
                return Ok(high);
            }
            // Keep short windows cheap. Once a file fills a batch, give
            // subsequent ones room up front instead of repeatedly growing
            // from the size of their first line. Long lines travel alone.
            batch.bytes.reserve_exact(BATCH_BYTES.max(line.len()));
        }
        let start = batch.bytes.len();
        batch.bytes.extend_from_slice(line);
        batch.hits.push(Hit {
            no,
            block: b,
            hash,
            start,
            end: batch.bytes.len(),
        });
    }
    Ok(high)
}

/// The lines of one stream for blocks `from..=to`, read from `files` in
/// order, each block exactly once and in order: the input that
/// [`crate::node::NodeReader`] needs, from files with rewinds, repeats or
/// gaps outside the window.
///
/// It applies the module's rewind rule: the first copy of a block is
/// passed, a later copy must equal it, and a block with two different
/// copies is an error. A cut-off last line of a plain file (no newline
/// after it) is skipped; any other malformed line is an error. Blocks
/// missing from the window are an error at the end. Before returning the
/// final block, the reader scans the rest of the supplied files for
/// conflicting repeats and, with [`WindowReader::scan_to`], for gaps.
///
/// Each file is read by a thread of its own, the one being passed and up
/// to two after it at a time, so the hours read only for copies cost the
/// time of the largest and not of their sum. Lines, checks and errors come
/// in the order that reading one file after another gives. A file that
/// is still being written is opened earlier than it would be read in turn.
///
/// An error while reading a file (a cut-off `.gz`, a damaged `.zst`) is
/// passed on as it is. Only when every file was read to its end without
/// one, the window's last blocks were not there and no later block was
/// either, does [`WindowReader::ran_out`] say so: callers that may stop
/// early (`extract` without `--to`, a load with no end given) check that,
/// never the error's kind. A block missing with a later one in the files
/// is a gap, wherever the window ends.
///
/// ```no_run
/// use hyperghost::check::WindowReader;
/// use hyperghost::node::NodeReader;
/// use hyperghost::Scale;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let (from, to) = (885_820_001, 885_830_000);
/// let diffs = WindowReader::new(
///     ["node_raw_book_diffs_by_block/hourly/20260206/16"], from, to);
/// let fills = WindowReader::new(
///     ["node_fills_by_block/hourly/20260206/16"], from, to);
/// let data = NodeReader::new("SOL", Scale::perp(2))
///     .blocks(Some(from), Some(to))
///     .read(diffs.into_buf_read(), fills.into_buf_read())?;
/// # Ok(()) }
/// ```
pub struct WindowReader {
    /// Files not yet opened.
    files: VecDeque<PathBuf>,
    /// Files being read, in order: the one whose lines are passed now and
    /// up to [`READ_AHEAD`] after it.
    scans: VecDeque<Scan>,
    /// Lines of the file at the front of `scans`, and the next to take.
    batch: Batch,
    at: usize,
    /// The line last returned by `next_block`, in `batch.bytes`.
    cur: std::ops::Range<usize>,
    /// Tells this reader's threads to stop when it is dropped.
    cancel: Arc<AtomicBool>,
    file: String,
    from: u64,
    to: u64,
    next: Option<u64>,
    seen: FxHashMap<u64, u64>,
    out: Vec<u8>,
    pos: usize,
    ran_out: Option<u64>,
    /// Blocks up to here are checked for conflicts and gaps; at least `to`.
    scan_to: u64,
    /// The highest block on any line read, in the window or not.
    high: Option<u64>,
}

impl WindowReader {
    /// Lines of blocks `from..=to` from `files`, in the order given.
    pub fn new<P: AsRef<Path>>(files: impl IntoIterator<Item = P>, from: u64, to: u64) -> Self {
        Self {
            files: files
                .into_iter()
                .map(|p| p.as_ref().to_path_buf())
                .collect(),
            scans: VecDeque::new(),
            batch: Batch::default(),
            at: 0,
            cur: 0..0,
            cancel: Arc::new(AtomicBool::new(false)),
            file: String::new(),
            from,
            to,
            next: (from <= to).then_some(from),
            seen: FxHashMap::default(),
            out: Vec::new(),
            pos: 0,
            ran_out: None,
            scan_to: to,
            high: None,
        }
    }

    /// Check blocks up to `end` as a window ending there would, while
    /// passing only those up to `to`: after the final block, the rest of
    /// the files must hold no conflicting copy of a block up to `end`, and
    /// no gap below the last block they hold up to `end`. Review finding
    /// R2 (2026-12-21): a window shortened because one stream ended early
    /// stopped checking the others at its new end, so a conflicting copy
    /// or a gap after it went unseen.
    #[must_use]
    pub fn scan_to(mut self, end: u64) -> Self {
        self.scan_to = end.max(self.to);
        self
    }

    /// The first block of the window the files do not hold, when every
    /// file was read cleanly to its end before it and holds no later block:
    /// the files end early, and every block before it was passed. `None`
    /// while reading, after a complete window, and after any other error
    /// (a damaged file, a conflicting copy, a malformed line, a gap, a
    /// block held only out of order).
    #[must_use]
    pub fn ran_out(&self) -> Option<u64> {
        self.ran_out
    }

    /// Wrap in a buffered reader.
    #[must_use]
    pub fn into_buf_read(self) -> io::BufReader<Self> {
        io::BufReader::with_capacity(1 << 20, self)
    }

    fn err(&self, msg: impl std::fmt::Display) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, format!("{}: {msg}", self.file))
    }

    /// Block `b` is missing and block `high` is in the files.
    fn gap(b: u64, high: u64) -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "block {b} is missing, but the files hold block {high} after it \
                 (run `hyperghost check`)"
            ),
        )
    }

    /// Start reading files, until [`READ_AHEAD`] are open past the first.
    fn read_ahead(&mut self) -> io::Result<()> {
        while self.scans.len() <= READ_AHEAD {
            let Some(path) = self.files.pop_front() else {
                break;
            };
            let file = path.to_string_lossy().into_owned();
            let (tx, rx) = sync_channel(BATCHES_AHEAD);
            let (from, to) = (self.from, self.scan_to);
            let cancel = Arc::clone(&self.cancel);
            std::thread::Builder::new()
                .name("hyperghost-window".to_owned())
                .spawn(move || {
                    let end = scan_file(&path, from, to, &tx, &cancel);
                    let _ = tx.send(end.map_or_else(Scanned::Failed, Scanned::End));
                })?;
            self.scans.push_back(Scan { rx, file });
        }
        Ok(())
    }

    /// Leave the next in-window line in `cur`, checking every copy.
    fn next_block(&mut self) -> io::Result<Option<u64>> {
        loop {
            if let Some(hit) = self.batch.hits.get(self.at) {
                self.at += 1;
                self.cur = hit.start..hit.end;
                let (no, b, h) = (hit.no, hit.block, hit.hash);
                if *self.seen.entry(b).or_insert(h) != h {
                    return Err(self.err(format!(
                        "line {no}: block {b} has two different copies; not merged"
                    )));
                }
                return Ok(Some(b));
            }
            self.read_ahead()?;
            let Some(scan) = self.scans.front() else {
                return Ok(None);
            };
            self.file.clone_from(&scan.file);
            // A thread that ends without its last message has panicked: an
            // error, never the end of the file.
            let next = scan
                .rx
                .recv()
                .map_err(|_| self.err("the reading thread stopped"))?;
            match next {
                Scanned::Batch(batch) => {
                    self.batch = batch;
                    self.at = 0;
                }
                Scanned::End(high) => {
                    self.high = self.high.max(high);
                    self.scans.pop_front();
                }
                Scanned::Failed(e) => {
                    self.scans.pop_front();
                    return Err(e);
                }
            }
        }
    }

    fn pull(&mut self) -> io::Result<bool> {
        let Some(want) = self.next else {
            return Ok(false);
        };
        while let Some(b) = self.next_block()? {
            if b != want {
                continue;
            }
            self.out.clear();
            self.out
                .extend_from_slice(&self.batch.bytes[self.cur.clone()]);
            if self.out.last() != Some(&b'\n') {
                self.out.push(b'\n');
            }
            if b == self.to {
                // Callers such as extract stop after the final line. Check
                // the tail now, keeping this line hidden if validation fails.
                self.next = None;
                self.pos = self.out.len();
                // Keep following the ordered stream even when another
                // input ended early. A block seen only before its predecessor
                // cannot fill a gap, but a later identical copy can.
                let mut through = b;
                while let Some(next) = self.next_block()? {
                    if through.checked_add(1) == Some(next) {
                        through = next;
                    }
                }
                if let Some(high) = self.high.filter(|&high| through < high.min(self.scan_to)) {
                    let missing = through + 1;
                    if self.seen.contains_key(&missing) {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("block {missing} is only before block {through}, out of order"),
                        ));
                    }
                    return Err(Self::gap(missing, high));
                }
            } else {
                self.next = Some(b + 1);
            }
            self.pos = 0;
            return Ok(true);
        }
        // The files hold `want`, on a line before the block that precedes
        // it (5, 7, 6): the data did not end, it is out of order. Audit
        // finding (2026-12-24): this was reported as files that ran out,
        // which a load with no end takes as leave to stop at an earlier
        // checkpoint.
        if self.seen.contains_key(&want) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "block {want} is in the files only before block {}, out of order; \
                     not reordered (run `hyperghost check`)",
                    want - 1
                ),
            ));
        }
        // Review finding R1 (2026-12-21): a later block in the files makes
        // this a gap, not the end of the data.
        if let Some(high) = self.high.filter(|&h| h > want) {
            return Err(Self::gap(want, high));
        }
        self.ran_out = Some(want);
        Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!(
                "blocks {want}..={} are not in the files (run `hyperghost check`)",
                self.to
            ),
        ))
    }
}

impl Drop for WindowReader {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Read for WindowReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.out.len() && !self.pull()? {
            return Ok(0);
        }
        let n = buf.len().min(self.out.len() - self.pos);
        buf[..n].copy_from_slice(&self.out[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_head_agrees_with_the_full_parse_or_declines() {
        let node = br#"{"local_time":"2026-12-16T19:00:00.03","block_time":"2026-12-16T18:59:59.79","block_number":1260135890,"events":[{"oid":1,"px":"1.5"}]}"#;
        let (b, h, _) = parse_line(node).unwrap();
        assert_eq!(fast_head(node), Some((b, h)));
        let mut nl = node.to_vec();
        nl.extend_from_slice(b"\r\n");
        assert_eq!(fast_head(&nl), Some((b, h)));
        // Another write time, same content: same hash.
        let later = br#"{"local_time":"2026-12-16T19:05:00.00","block_time":"2026-12-16T18:59:59.79","block_number":1260135890,"events":[{"oid":1,"px":"1.5"}]}"#;
        assert_eq!(fast_head(later), Some((b, h)));
        assert_eq!(
            fast_head(br#"{"local_time":"a","block_time":"t","block_number":7,"events":[]}"#)
                .map(|x| x.0),
            Some(7)
        );
        // Anything else goes to the full parser.
        for line in [
            &br#"{"block_time":"t","block_number":7,"events":[]}"#[..],
            br#"{"local_time":"a","block_time":"t","block_number":07,"events":[]}"#,
            br#"{"local_time":"a","block_time":"t","block_number":7,"events":[] }"#,
            br#"{"local_time":"a","block_time":"t","block_number":7,"events": []}"#,
            br#"{"local_time":"a","block_time":"t\"","block_number":7,"events":[]}"#,
            br#"{"local_time":"a","block_time":"t","block_number":7,"events":[],"x":1}"#,
            br#"{"local_time":"a","block_time":"t","block_number":99999999999999999999,"events":[]}"#,
            br#"{"local_time":"a","block_time":"t","block_number":7,"events":[]"#,
            b"",
        ] {
            assert_eq!(fast_head(line), None, "{}", String::from_utf8_lossy(line));
        }
    }

    #[test]
    fn ordered_runs_match_sequential_reads() {
        // Every seven-row ordering of four heights, with gaps and repeats.
        for mut code in 0..4_u64.pow(7) {
            let mut scan = StreamScan::new(Stream::Diffs);
            let mut rows = [0; 7];
            for row in &mut rows {
                *row = code % 4 + 1;
                code /= 4;
                scan.push_run(*row);
            }
            let ends = ordered_ends(&scan.runs);
            for start in 1..=4 {
                let mut through = start - 1;
                for b in rows {
                    if b == through + 1 {
                        through = b;
                    }
                }
                if through >= start {
                    assert_eq!(
                        *ends.range(..=start).next_back().unwrap().1,
                        through,
                        "{rows:?} from {start}"
                    );
                }
            }
        }
    }

    #[test]
    fn formats_time() {
        assert_eq!(fmt_ns(0), "1970-01-01T00:00:00.000Z");
        let ns = node::parse_time_ns("2026-12-16T19:16:30.966113088").unwrap();
        assert_eq!(fmt_ns(ns), "2026-12-16T19:16:30.966Z");
        let ns = node::parse_time_ns("2024-02-29T23:59:59.999").unwrap();
        assert_eq!(fmt_ns(ns), "2024-02-29T23:59:59.999Z");
    }

    #[test]
    fn range_ops() {
        let r = |a, b| Range { from: a, to: b };
        assert_eq!(merge(vec![r(5, 6), r(1, 3), r(4, 4)]), vec![r(1, 6)]);
        assert_eq!(
            intersect(&[r(1, 10)], &[r(3, 4), r(8, 12)]),
            vec![r(3, 4), r(8, 10)]
        );
        assert_eq!(
            subtract(&[r(1, 10)], &[r(3, 4), r(10, 10)]),
            vec![r(1, 2), r(5, 9)]
        );
        assert!(contains(&[r(1, 2), r(5, 9)], 7));
        assert!(!contains(&[r(1, 2), r(5, 9)], 3));
    }

    #[test]
    fn names() {
        let p = Path::new("data/node_raw_book_diffs_by_block/hourly/20261216/9");
        assert_eq!(Stream::of_path(p), Some(Stream::Diffs));
        assert_eq!(hour_of(p).unwrap().2, "20261216/9");
        let c = Path::new("sol_1260150000_l4_checkpoint.json.gz");
        assert_eq!(height_in_name(c), Some(1_260_150_000));
        assert_eq!(checkpoint_kind(c), Some("l4"));
        let a = Path::new("periodic_abci_states/20261216/1260150000.rmp");
        assert_eq!(checkpoint_kind(a), Some("abci_state"));
        assert_eq!(height_in_name(a), Some(1_260_150_000));
    }
}
