//! Keep only what you replay (ROADMAP M28, `hyperghost extract`).
//!
//! A node writes about 100 GB of output a day, every coin in one file per
//! hour. [`extract`] reads it once, keeps the coins you name and the blocks
//! between two checkpoints, and writes an archive that replays to the same
//! events and the same books as the raw files: every line keeps its block
//! number, times and the bytes of every event it keeps, and blocks with no
//! event for your coins stay in as empty lines, so the archive has no gaps.
//!
//! # Layout (format version 1)
//!
//! ```text
//! <archive>/
//!   hyperghost-archive.json                         the manifest, written last
//!   checkpoints/<height>_l4_checkpoint.json.gz     compute-l4-snapshots format, your coins only
//!   node_raw_book_diffs_by_block/<from>_<to>.jsonl.gz
//!   node_fills_by_block/<from>_<to>.jsonl.gz
//!   node_order_statuses_by_block/<from>_<to>.jsonl.gz   if the input has statuses
//! ```
//!
//! Each data file holds one checkpoint interval, blocks `from..=to`, where
//! `from - 1` and `to` are checkpoints in `checkpoints/`. Lines are the
//! node's `--batch-by-block` lines (`{"local_time", "block_time",
//! "block_number", "events"}`), with the events of other coins removed.
//! Because the folder names are the node's, [`crate::check`] and every
//! node loader read an archive as they read a node's own files.
//!
//! [`Archive::open`] refuses a directory without a manifest (an extract
//! that did not finish) and a manifest whose `format` or `version` it does
//! not know. [`Archive`] is a [`Source`]: load and verify it like a node
//! directory.
//!
//! # Range
//!
//! An archive starts right after a checkpoint and ends at one, because a
//! replay can only start from a book and is only verified where it meets
//! one. `from_block` picks the last checkpoint before it as the seed;
//! `to_block` picks the last checkpoint at or before it as the end. With
//! no `to_block`, the archive ends at the last checkpoint the data reaches
//! in every stream, and [`Manifest::short`] names the checkpoints left out
//! and where each stream ended. Only files that end cleanly, with no block
//! after the first one missing, allow this: a gap (review finding R1) or a
//! damaged file anywhere (a cut-off `.gz` hour, a `.zst` frame that fails
//! its checksum) is an error, as is data that stops before `to_block`.
//!
//! # Memory
//!
//! Lines are streamed: memory holds one line per stream and the gzip
//! state, plus one checkpoint file while it is cut (two when comparing
//! duplicate heights). Verifying afterwards
//! loads one checkpoint interval at a time.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::fs::{self, File};
use std::io::{self, BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::check::{Stream, WindowReader};
use crate::market::Market;
use crate::node::{self, NodeError};
use crate::source::{Loaded, NodeFiles, Source, SourceError, Window};

/// The manifest's `format` field.
pub const FORMAT: &str = "hyperghost-archive";
/// The archive format version this build writes and reads.
pub const VERSION: u32 = 1;
/// The manifest's file name inside an archive.
pub const MANIFEST: &str = "hyperghost-archive.json";
/// [`FORMAT`] and [`MANIFEST`] as versions up to 0.12.0 wrote them, still
/// read.
const OLD_FORMAT: &str = "hl-replay-archive";
const OLD_MANIFEST: &str = "hl-replay-archive.json";

/// Errors from extracting or opening an archive.
#[derive(Debug)]
pub enum ExtractError {
    /// Reading or writing a file failed.
    Io(io::Error),
    /// A node file or checkpoint did not parse.
    Node(NodeError),
    /// The input does not allow the extract asked for, or an archive is
    /// not one this build reads.
    Invalid(String),
}

impl fmt::Display for ExtractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Node(e) => write!(f, "{e}"),
            Self::Invalid(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for ExtractError {}

impl From<io::Error> for ExtractError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<NodeError> for ExtractError {
    fn from(e: NodeError) -> Self {
        Self::Node(e)
    }
}

impl From<ExtractError> for SourceError {
    fn from(e: ExtractError) -> Self {
        match e {
            ExtractError::Io(e) => SourceError::Node(NodeError::Io(e)),
            ExtractError::Node(e) => SourceError::Node(e),
            ExtractError::Invalid(m) => SourceError::Missing(m),
        }
    }
}

fn invalid(msg: impl Into<String>) -> ExtractError {
    ExtractError::Invalid(msg.into())
}

/// The node files to extract from.
#[derive(Clone, Debug, Default)]
pub struct Input {
    /// Raw book diff files, in block order.
    pub diffs: Vec<PathBuf>,
    /// Fill files, in block order.
    pub fills: Vec<PathBuf>,
    /// Order status files, in block order; may be empty.
    pub statuses: Vec<PathBuf>,
    /// L4 checkpoints (`compute-l4-snapshots` output or info-server
    /// `l4Snapshots`) and their heights.
    pub checkpoints: Vec<(u64, PathBuf)>,
}

impl Input {
    /// The by-block files and checkpoints under a directory, found as
    /// [`crate::check::find`] finds them.
    ///
    /// # Errors
    ///
    /// [`ExtractError::Io`] when a directory cannot be listed.
    pub fn find(root: impl AsRef<Path>, checkpoints: Option<&Path>) -> Result<Self, ExtractError> {
        let f = crate::check::find(root, checkpoints)?;
        let mut cks = Vec::new();
        for (h, kind, p) in f.checkpoints {
            let parquet = p
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("parquet"));
            match (h, kind) {
                (Some(h), "l4") if !parquet => cks.push((h, p)),
                (Some(_), "l4") => {
                    return Err(invalid(format!(
                        "{}: .parquet checkpoints are read by the Python package \
                         (hyperghost.extract converts them); the command line reads JSON checkpoints",
                        p.display()
                    )));
                }
                // abci states need compute-l4-snapshots first; check says so.
                _ => {}
            }
        }
        Ok(Self {
            diffs: f.diffs,
            fills: f.fills,
            statuses: f.statuses,
            checkpoints: cks,
        })
    }

    fn stream(&self, s: Stream) -> &[PathBuf] {
        match s {
            Stream::Diffs => &self.diffs,
            Stream::Fills => &self.fills,
            Stream::Statuses => &self.statuses,
        }
    }
}

/// What to keep.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Coins to keep, as the node names them (`"BTC"`, `"xyz:GOLD"`).
    pub coins: Vec<String>,
    /// First block wanted; the archive starts after the last checkpoint
    /// before it.
    pub from_block: Option<u64>,
    /// Last block wanted; the archive ends at the last checkpoint at or
    /// before it.
    pub to_block: Option<u64>,
    /// `szDecimals` per coin, recorded in the manifest so a reader needs
    /// no metadata. Optional.
    pub sz_decimals: BTreeMap<String, u32>,
}

/// One data file of an archive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Path inside the archive.
    pub path: String,
    /// Lines (blocks) in the file.
    pub blocks: u64,
    /// Events kept.
    pub events: u64,
    /// Bytes on disk.
    pub bytes: u64,
}

/// One checkpoint interval: blocks `from..=to`, seeded by the checkpoint
/// at `from - 1` and checked against the one at `to`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    /// First block.
    pub from: u64,
    /// Last block, a checkpoint height.
    pub to: u64,
    /// Book diffs.
    pub diffs: FileEntry,
    /// Fills.
    pub fills: FileEntry,
    /// Order statuses, when the input had them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statuses: Option<FileEntry>,
}

/// One checkpoint of an archive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointEntry {
    /// The book after this block.
    pub height: u64,
    /// Path inside the archive.
    pub path: String,
    /// Resting orders per coin.
    pub orders: BTreeMap<String, u64>,
    /// Bytes on disk.
    pub bytes: u64,
}

/// Totals for one stream.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamTotals {
    /// Blocks written.
    pub blocks: u64,
    /// Events read, every coin.
    pub events_read: u64,
    /// Events kept.
    pub events_kept: u64,
    /// Uncompressed bytes of the lines read.
    pub bytes_read: u64,
    /// Compressed bytes written.
    pub bytes_written: u64,
}

/// The result of checking one coin of an archive against its checkpoints.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verified {
    /// Coin.
    pub coin: String,
    /// Checkpoints the replayed book matched exactly, queue order included.
    pub checkpoints_matched: u64,
    /// Events replayed.
    pub events: u64,
}

/// An archive's manifest (`hyperghost-archive.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    /// Always [`FORMAT`].
    pub format: String,
    /// The format version, [`VERSION`] for this build.
    pub version: u32,
    /// The hyperghost that wrote it.
    pub written_by: String,
    /// Coins kept.
    pub coins: Vec<String>,
    /// `szDecimals` per coin, where given.
    #[serde(default)]
    pub sz_decimals: BTreeMap<String, u32>,
    /// First block (the seed checkpoint's height + 1).
    pub from_block: u64,
    /// Last block (the last checkpoint's height).
    pub to_block: u64,
    /// Block range asked for, if any.
    pub asked: AskedRange,
    /// Checkpoints, seed first.
    pub checkpoints: Vec<CheckpointEntry>,
    /// Checkpoint intervals, in order.
    pub segments: Vec<Segment>,
    /// Totals per stream (`diffs`, `fills`, `statuses`).
    pub totals: BTreeMap<String, StreamTotals>,
    /// Per coin, the replay check run after writing; empty when skipped.
    #[serde(default)]
    pub verified: Vec<Verified>,
    /// Set when no `to_block` was asked and the data ended before the
    /// last checkpoint found: the archive stops at the last checkpoint
    /// every stream reaches. Absent from the file otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short: Option<Shortfall>,
}

/// Where the data ran out, for an extract with no `to_block` that stopped
/// before the last checkpoint found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shortfall {
    /// Checkpoints after the archive's `to_block` that the data does not
    /// reach in every stream, so they were left out.
    pub unreached: Vec<u64>,
    /// Each stream whose files ended early (every file read cleanly to
    /// its end), with the last block they hold.
    pub ended: BTreeMap<String, u64>,
}

/// A block range as asked, for the manifest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedRange {
    /// First block asked for.
    pub from_block: Option<u64>,
    /// Last block asked for.
    pub to_block: Option<u64>,
}

#[derive(Deserialize)]
struct RawLine<'a> {
    #[serde(borrow)]
    local_time: &'a RawValue,
    #[serde(borrow)]
    block_time: &'a RawValue,
    block_number: u64,
    #[serde(borrow)]
    events: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
struct CoinOf<'a> {
    #[serde(borrow)]
    coin: &'a str,
}

// Keep the field order of node::StatusEv and node::StatusOrder for
// positional arrays. Object inputs only need to supply the order coin.
#[derive(Deserialize)]
struct StatusOf<'a> {
    #[serde(default, rename = "status")]
    _status: IgnoredAny,
    #[serde(borrow)]
    order: StatusOrderOf<'a>,
}

#[derive(Deserialize)]
struct StatusOrderOf<'a> {
    #[serde(default, rename = "cloid")]
    _cloid: IgnoredAny,
    #[serde(borrow)]
    coin: &'a str,
    #[serde(default, rename = "oid")]
    _oid: IgnoredAny,
    #[serde(default, rename = "tif")]
    _tif: IgnoredAny,
    #[serde(default, rename = "reduceOnly")]
    _reduce_only: IgnoredAny,
}

/// The coin an event of stream `s` belongs to.
fn coin_of<'a>(s: Stream, ev: &'a RawValue) -> Result<&'a str, serde_json::Error> {
    match s {
        Stream::Diffs => serde_json::from_str::<CoinOf<'a>>(ev.get()).map(|c| c.coin),
        Stream::Fills => {
            serde_json::from_str::<(&'a RawValue, CoinOf<'a>)>(ev.get()).map(|(_, c)| c.coin)
        }
        // Like the node reader, try [user, status] before a positional
        // bare [status, order]. Ordinary objects keep the direct path.
        Stream::Statuses if ev.get().starts_with('[') => {
            serde_json::from_str::<(IgnoredAny, StatusOf<'a>)>(ev.get())
                .map(|(_, s)| s)
                .or_else(|_| serde_json::from_str::<StatusOf<'a>>(ev.get()))
                .map(|s| s.order.coin)
        }
        Stream::Statuses => serde_json::from_str::<StatusOf<'a>>(ev.get()).map(|s| s.order.coin),
    }
}

/// Keep the events of `coins` in one by-block line. Returns the new line
/// (without newline), its block number, and the events read and kept.
fn cut_line(
    s: Stream,
    line: &str,
    coins: &[String],
    out: &mut Vec<u8>,
) -> Result<(u64, u64, u64), String> {
    let l: RawLine<'_> = serde_json::from_str(line).map_err(|e| e.to_string())?;
    out.clear();
    out.extend_from_slice(b"{\"local_time\":");
    out.extend_from_slice(l.local_time.get().as_bytes());
    out.extend_from_slice(b",\"block_time\":");
    out.extend_from_slice(l.block_time.get().as_bytes());
    out.extend_from_slice(b",\"block_number\":");
    out.extend_from_slice(l.block_number.to_string().as_bytes());
    out.extend_from_slice(b",\"events\":[");
    let mut kept = 0;
    for ev in &l.events {
        let c = coin_of(s, ev).map_err(|e| format!("block {}: {e}", l.block_number))?;
        if coins.iter().any(|k| k == c) {
            if kept > 0 {
                out.push(b',');
            }
            out.extend_from_slice(ev.get().as_bytes());
            kept += 1;
        }
    }
    out.extend_from_slice(b"]}");
    Ok((l.block_number, l.events.len() as u64, kept))
}

fn stream_dir(s: Stream) -> &'static str {
    match s {
        Stream::Diffs => "node_raw_book_diffs_by_block",
        Stream::Fills => "node_fills_by_block",
        Stream::Statuses => "node_order_statuses_by_block",
    }
}

fn gz(path: &Path) -> io::Result<GzEncoder<BufWriter<File>>> {
    // Fixed header (no name, mtime 0): the same input gives the same bytes.
    Ok(flate2::GzBuilder::new().write(
        BufWriter::with_capacity(1 << 20, File::create(path)?),
        Compression::default(),
    ))
}

fn finish(enc: GzEncoder<BufWriter<File>>) -> io::Result<()> {
    enc.finish()?
        .into_inner()
        .map_err(io::IntoInnerError::into_error)?
        .sync_all()
}

/// What one stream's pass wrote.
struct StreamOut {
    segments: Vec<FileEntry>,
    totals: StreamTotals,
    /// No explicit end was asked and the files ended cleanly before this
    /// block: the first one missing.
    short: Option<u64>,
}

/// Cut one stream into checkpoint intervals.
fn cut_stream(
    s: Stream,
    files: &[PathBuf],
    ends: &[u64],
    from: u64,
    out_dir: &Path,
    coins: &[String],
    strict: bool,
) -> Result<StreamOut, ExtractError> {
    let to = *ends.last().expect("at least one end");
    let dir = out_dir.join(stream_dir(s));
    fs::create_dir_all(&dir)?;
    // A file can start outside the requested range and rewind into it.
    // Only the contents, not the first height, can establish disjointness.
    let mut reader = WindowReader::new(files, from, to).into_buf_read();
    let mut out = StreamOut {
        segments: Vec::with_capacity(ends.len()),
        totals: StreamTotals::default(),
        short: None,
    };
    let mut seg_from = from;
    let mut line = String::new();
    let mut buf = Vec::with_capacity(1 << 16);
    for &end in ends {
        let rel = format!("{}/{seg_from}_{end}.jsonl.gz", stream_dir(s));
        let path = out_dir.join(&rel);
        let mut enc = gz(&path)?;
        let mut entry = FileEntry {
            path: rel,
            blocks: 0,
            events: 0,
            bytes: 0,
        };
        for want in seg_from..=end {
            line.clear();
            let n = match reader.read_line(&mut line) {
                Ok(n) => n,
                // Only the reader's own account of a clean end of the
                // files allows stopping early: a damaged file (a cut-off
                // `.gz` hour, a bad `.zst` frame) is an error wherever it is.
                Err(e) => match reader.get_ref().ran_out() {
                    Some(missing) if !strict => {
                        drop(enc);
                        fs::remove_file(&path)?;
                        out.short = Some(missing);
                        return Ok(out);
                    }
                    _ => return Err(ExtractError::Io(e)),
                },
            };
            if n == 0 {
                return Err(invalid(format!(
                    "{}: ended at block {} before block {end}",
                    s.name(),
                    want.saturating_sub(1)
                )));
            }
            let (b, read, kept) = cut_line(s, line.trim_end(), coins, &mut buf)
                .map_err(|e| invalid(format!("{}: {e}", s.name())))?;
            if b != want {
                return Err(invalid(format!(
                    "{}: expected block {want}, read {b}",
                    s.name()
                )));
            }
            buf.push(b'\n');
            enc.write_all(&buf)?;
            out.totals.bytes_read += line.len() as u64;
            out.totals.events_read += read;
            entry.events += kept;
            entry.blocks += 1;
        }
        finish(enc)?;
        entry.bytes = fs::metadata(&path)?.len();
        out.totals.blocks += entry.blocks;
        out.totals.events_kept += entry.events;
        out.totals.bytes_written += entry.bytes;
        out.segments.push(entry);
        seg_from = end.saturating_add(1);
    }
    Ok(out)
}

/// Write the coins of one checkpoint in the layout the file came in:
/// any of the three [`node::read_checkpoint`] takes.
fn cut_checkpoint(
    group: &[(u64, PathBuf)],
    coins: &[String],
    out_dir: &Path,
) -> Result<CheckpointEntry, ExtractError> {
    let (height, src) = (group[0].0, &group[0].1);
    let mut text = String::new();
    io::Read::read_to_string(&mut node::open(src)?, &mut text)?;
    let bad = |e: serde_json::Error| invalid(format!("{}: {e}", src.display()));
    let (stated, books) = node::checkpoint_books(&text).map_err(bad)?;
    if let Some(h) = stated.filter(|&h| h != height) {
        return Err(invalid(format!(
            "{}: named for height {height}, says {h}",
            src.display()
        )));
    }
    // Extraction has no required scale. Compare the requested raw JSON
    // books, ignoring compression, the outer wrapper and other markets.
    for (_, path) in &group[1..] {
        let mut other = String::new();
        io::Read::read_to_string(&mut node::open(path)?, &mut other)?;
        let (h, alternative) = node::checkpoint_books(&other)
            .map_err(|e| invalid(format!("{}: {e}", path.display())))?;
        if h.is_some_and(|v| v != height)
            || coins.iter().any(|coin| {
                let a = books.iter().filter(|(c, _)| c == coin);
                let b = alternative.iter().filter(|(c, _)| c == coin);
                !a.map(|(_, v)| v.get()).eq(b.map(|(_, v)| v.get()))
            })
        {
            return Err(invalid(format!(
                "conflicting checkpoints at height {height}: {} and {}",
                src.display(),
                path.display()
            )));
        }
    }
    let (open, close) = match stated {
        Some(_) if text.trim_start().starts_with('{') => {
            (format!("{{\"height\":{height},\"books\":["), "]}")
        }
        Some(_) => (format!("[{height},["), "]]"),
        None => ("[".to_owned(), "]"),
    };
    let rel = format!("checkpoints/{height}_l4_checkpoint.json.gz");
    let path = out_dir.join(&rel);
    let mut enc = gz(&path)?;
    let mut orders = BTreeMap::new();
    enc.write_all(open.as_bytes())?;
    for (i, coin) in coins.iter().enumerate() {
        let raw = books
            .iter()
            .find(|(c, _)| c == coin)
            .ok_or_else(|| invalid(format!("{}: no {coin} book", src.display())))?
            .1;
        // Counted as the replay and `check` count them: an untriggered stop
        // is in the file and does not rest.
        orders.insert(coin.clone(), node::resting_in(raw).map_err(bad)?);
        if i > 0 {
            enc.write_all(b",")?;
        }
        enc.write_all(b"[")?;
        enc.write_all(serde_json::to_string(coin).expect("a string").as_bytes())?;
        enc.write_all(b",")?;
        enc.write_all(raw.get().as_bytes())?;
        enc.write_all(b"]")?;
    }
    enc.write_all(close.as_bytes())?;
    finish(enc)?;
    Ok(CheckpointEntry {
        height,
        path: rel,
        orders,
        bytes: fs::metadata(&path)?.len(),
    })
}

/// Pick the seed and the checkpoint ends for the range asked.
fn plan(cks: &[(u64, PathBuf)], o: &Options) -> Result<(usize, Vec<usize>), ExtractError> {
    if cks.is_empty() {
        return Err(invalid(
            "no checkpoint found: an archive starts from one (hl-node compute-l4-snapshots)",
        ));
    }
    let seed = match o.from_block {
        Some(f) => cks.iter().rposition(|c| c.0 < f).ok_or_else(|| {
            invalid(format!(
                "no checkpoint before block {f}: the first is at {}",
                cks[0].0
            ))
        })?,
        None => 0,
    };
    let ends: Vec<usize> = (seed + 1..cks.len())
        .filter(|&i| cks[i].0 > cks[seed].0 && o.to_block.is_none_or(|t| cks[i].0 <= t))
        .collect();
    if ends.is_empty() {
        return Err(invalid(format!(
            "no checkpoint after {} {}: nothing could be verified",
            cks[seed].0,
            o.to_block
                .map_or_else(String::new, |t| format!("and at or before block {t}"))
        )));
    }
    Ok((seed, ends))
}

/// Cut each stream on its own thread.
fn cut_streams(
    input: &Input,
    streams: &[Stream],
    heights: &[u64],
    from: u64,
    out: &Path,
    coins: &[String],
    strict: bool,
) -> Result<Vec<StreamOut>, ExtractError> {
    let results: Vec<Result<StreamOut, ExtractError>> = std::thread::scope(|sc| {
        let handles: Vec<_> = streams
            .iter()
            .map(|&s| {
                let files = input.stream(s);
                sc.spawn(move || cut_stream(s, files, heights, from, out, coins, strict))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("an extract thread panicked"))
            .collect()
    });
    results.into_iter().collect()
}

fn unique_coins(requested: &[String]) -> Vec<String> {
    // Preserve request order without writing a second checkpoint book
    // when a name recurs after another market.
    let mut unique_coins = std::collections::BTreeSet::new();
    requested
        .iter()
        .filter(|c| unique_coins.insert(*c))
        .cloned()
        .collect()
}

/// Extract `o.coins` from `input` into the new directory `out`.
///
/// Reads every stream once, through [`WindowReader`] (so a block the node
/// wrote twice after a restart is kept once, and a gap or conflicting copy
/// is an error), and writes the archive described in the module docs. The
/// manifest is written last. The archive is not replayed here; see
/// [`Archive::verify`].
///
/// # Errors
///
/// [`ExtractError`] when `out` exists and is not empty, no coin is named,
/// the checkpoints do not bound any block of the range, a coin is missing
/// from a checkpoint, or the data has a gap or conflict inside the range
/// (or, with `to_block`, ends before it).
pub fn extract(
    input: &Input,
    o: &Options,
    out: impl AsRef<Path>,
) -> Result<Manifest, ExtractError> {
    let out = out.as_ref();
    if o.coins.is_empty() {
        return Err(invalid("name at least one coin"));
    }
    if out.exists() && fs::read_dir(out)?.next().is_some() {
        return Err(invalid(format!(
            "{}: exists and is not empty; extract writes a new directory",
            out.display()
        )));
    }
    if input.diffs.is_empty() || input.fills.is_empty() {
        return Err(invalid(
            "no book diff or fill files found (the node needs --write-raw-book-diffs \
             --write-fills --batch-by-block)",
        ));
    }
    let coins = unique_coins(&o.coins);
    let mut paths = input.checkpoints.clone();
    paths.sort();
    paths.dedup();
    let groups: Vec<_> = paths.chunk_by(|a, b| a.0 == b.0).collect();
    let cks: Vec<_> = groups.iter().map(|g| g[0].clone()).collect();
    let (seed, ends) = plan(&cks, o)?;
    let from = cks[seed].0 + 1;
    let heights: Vec<u64> = ends.iter().map(|&i| cks[i].0).collect();
    fs::create_dir_all(out.join("checkpoints"))?;

    let mut streams = vec![Stream::Diffs, Stream::Fills];
    if !input.statuses.is_empty() {
        streams.push(Stream::Statuses);
    }
    let mut outs = cut_streams(
        input,
        &streams,
        &heights,
        from,
        out,
        &coins,
        o.to_block.is_some(),
    )?;
    // Keep the intervals every stream finished.
    let done = outs.iter().map(|o| o.segments.len()).min().unwrap_or(0);
    let short = shortfall(&streams, &outs, &heights[done..]);
    if done == 0 {
        return Err(not_reached(heights[0], from, short.as_ref()));
    }
    for so in &mut outs {
        for extra in so.segments.drain(done..) {
            fs::remove_file(out.join(&extra.path))?;
            so.totals.blocks -= extra.blocks;
            so.totals.events_kept -= extra.events;
            so.totals.bytes_written -= extra.bytes;
        }
    }
    let heights = &heights[..done];

    let mut checkpoints = Vec::with_capacity(done + 1);
    for i in std::iter::once(seed).chain(ends[..done].iter().copied()) {
        checkpoints.push(cut_checkpoint(groups[i], &coins, out)?);
    }
    let mut segments = Vec::with_capacity(done);
    let mut seg_from = from;
    for (k, &end) in heights.iter().enumerate() {
        segments.push(Segment {
            from: seg_from,
            to: end,
            diffs: outs[0].segments[k].clone(),
            fills: outs[1].segments[k].clone(),
            statuses: outs.get(2).map(|o| o.segments[k].clone()),
        });
        seg_from = end.saturating_add(1);
    }
    let totals = streams
        .iter()
        .zip(&outs)
        .map(|(s, o)| (s.name().to_owned(), o.totals.clone()))
        .collect();
    let m = Manifest {
        format: FORMAT.to_owned(),
        version: VERSION,
        written_by: format!("hyperghost {}", env!("CARGO_PKG_VERSION")),
        coins,
        sz_decimals: o.sz_decimals.clone(),
        from_block: from,
        to_block: *heights.last().expect("done > 0"),
        asked: AskedRange {
            from_block: o.from_block,
            to_block: o.to_block,
        },
        checkpoints,
        segments,
        totals,
        verified: Vec::new(),
        short,
    };
    write_manifest(out, &m)?;
    Ok(m)
}

/// The streams whose files ended early and the checkpoints left out, if
/// any stream did.
fn shortfall(streams: &[Stream], outs: &[StreamOut], unreached: &[u64]) -> Option<Shortfall> {
    let ended: BTreeMap<String, u64> = streams
        .iter()
        .zip(outs)
        .filter_map(|(s, o)| Some((s.name().to_owned(), o.short?.saturating_sub(1))))
        .collect();
    (!ended.is_empty()).then(|| Shortfall {
        unreached: unreached.to_vec(),
        ended,
    })
}

/// No interval was finished in every stream.
fn not_reached(first: u64, from: u64, short: Option<&Shortfall>) -> ExtractError {
    let mut ends = String::new();
    for (s, b) in short.iter().flat_map(|s| &s.ended) {
        let _ = write!(ends, "{s} end at block {b}; ");
    }
    invalid(format!(
        "the data does not reach checkpoint {first} from block {from} in every stream \
         ({ends}run `hyperghost check`)"
    ))
}

fn write_manifest(dir: &Path, m: &Manifest) -> Result<(), ExtractError> {
    let tmp = dir.join(format!("{MANIFEST}.tmp"));
    let mut f = BufWriter::new(File::create(&tmp)?);
    serde_json::to_writer_pretty(&mut f, m).map_err(|e| invalid(e.to_string()))?;
    f.write_all(b"\n")?;
    f.into_inner()
        .map_err(io::IntoInnerError::into_error)?
        .sync_all()?;
    fs::rename(tmp, dir.join(MANIFEST))?;
    Ok(())
}

/// An archive written by [`extract`].
#[derive(Clone, Debug)]
pub struct Archive {
    /// Its directory.
    pub dir: PathBuf,
    /// Its manifest.
    pub manifest: Manifest,
}

impl Archive {
    // Verification walks the listed segments. It cannot detect an omitted
    // interval by replaying only the remaining ones.
    fn check_intervals(&self) -> Result<(), ExtractError> {
        let m = &self.manifest;
        if m.segments.is_empty()
            || m.checkpoints.len() != m.segments.len() + 1
            || m.segments.first().map(|s| s.from) != Some(m.from_block)
            || m.segments.last().map(|s| s.to) != Some(m.to_block)
        {
            return Err(invalid("archive segments do not cover its declared range"));
        }
        for (s, pair) in m.segments.iter().zip(m.checkpoints.windows(2)) {
            if pair[0].height.checked_add(1) != Some(s.from)
                || s.to != pair[1].height
                || s.from > s.to
            {
                return Err(invalid(format!(
                    "archive segment {}..={} does not match its checkpoints",
                    s.from, s.to
                )));
            }
            let blocks = s.to - pair[0].height;
            if s.diffs.blocks != blocks
                || s.fills.blocks != blocks
                || s.statuses.as_ref().is_some_and(|f| f.blocks != blocks)
            {
                return Err(invalid(format!(
                    "archive segment {}..={} needs {blocks} blocks per stream",
                    s.from, s.to
                )));
            }
        }
        Ok(())
    }

    /// Open an archive and check its manifest.
    ///
    /// # Errors
    ///
    /// [`ExtractError::Invalid`] when the manifest is missing (an extract
    /// that did not finish), is not a hyperghost archive, or has a version
    /// this build does not read, has inconsistent checkpoint intervals, or names a file outside the archive;
    /// [`ExtractError::Io`] when a file listed
    /// in it is missing.
    pub fn open(dir: impl AsRef<Path>) -> Result<Self, ExtractError> {
        #[derive(Deserialize)]
        struct Head {
            format: String,
            version: u32,
        }
        let dir = dir.as_ref().to_path_buf();
        let mut path = dir.join(MANIFEST);
        if !path.exists() && dir.join(OLD_MANIFEST).exists() {
            path = dir.join(OLD_MANIFEST);
        }
        let text = fs::read_to_string(&path).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                invalid(format!(
                    "{}: no {MANIFEST}: not an archive, or its extract did not finish",
                    dir.display()
                ))
            } else {
                ExtractError::Io(e)
            }
        })?;
        let head: Head =
            serde_json::from_str(&text).map_err(|e| invalid(format!("{}: {e}", path.display())))?;
        if head.format != FORMAT && head.format != OLD_FORMAT {
            return Err(invalid(format!(
                "{}: format {:?}, not {FORMAT:?}",
                path.display(),
                head.format
            )));
        }
        if head.version != VERSION {
            return Err(invalid(format!(
                "{}: archive format version {}; this hyperghost {} reads version {VERSION} only",
                path.display(),
                head.version,
                env!("CARGO_PKG_VERSION")
            )));
        }
        let manifest: Manifest =
            serde_json::from_str(&text).map_err(|e| invalid(format!("{}: {e}", path.display())))?;
        let a = Self { dir, manifest };
        a.check_intervals()?;
        for p in a.paths() {
            // A name inside the directory: not absolute, no `..`.
            if !Path::new(p)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            {
                return Err(invalid(format!(
                    "{}: {p:?} is not a path inside the archive",
                    path.display()
                )));
            }
            if !a.dir.join(p).is_file() {
                return Err(invalid(format!(
                    "{}: listed in the manifest, missing",
                    a.dir.join(p).display()
                )));
            }
        }
        Ok(a)
    }

    fn paths(&self) -> impl Iterator<Item = &str> {
        let m = &self.manifest;
        m.checkpoints
            .iter()
            .map(|c| c.path.as_str())
            .chain(m.segments.iter().flat_map(|s| {
                [Some(&s.diffs), Some(&s.fills), s.statuses.as_ref()]
                    .into_iter()
                    .flatten()
                    .map(|f| f.path.as_str())
            }))
    }

    /// A market for `coin` from the manifest's `szDecimals`.
    ///
    /// # Errors
    ///
    /// [`ExtractError::Invalid`] when the coin is not in the archive or
    /// its `szDecimals` was not recorded (build the [`Market`] yourself).
    pub fn market(&self, coin: &str) -> Result<Market, ExtractError> {
        if !self.manifest.coins.iter().any(|c| c == coin) {
            return Err(invalid(format!(
                "{coin} is not in this archive (it has {})",
                self.manifest.coins.join(", ")
            )));
        }
        let d =
            self.manifest.sz_decimals.get(coin).ok_or_else(|| {
                invalid(format!("the archive does not record {coin}'s szDecimals"))
            })?;
        if *d > 6 {
            return Err(invalid(format!("{coin}: szDecimals {d} is over 6")));
        }
        Ok(Market::perp(coin, *d))
    }

    /// The archive's files for window `w`: the checkpoint intervals that
    /// meet it and every checkpoint, ready for [`Source::load`].
    #[must_use]
    pub fn files(&self, w: Window) -> NodeFiles {
        let m = &self.manifest;
        let seed = w
            .from_block
            .and_then(|f| m.checkpoints.iter().rev().find(|c| c.height < f))
            .map_or(m.from_block - 1, |c| c.height);
        let segs: Vec<&Segment> = m
            .segments
            .iter()
            .filter(|s| s.to > seed && w.to_block.is_none_or(|t| s.from <= t))
            .collect();
        let path = |f: &FileEntry| self.dir.join(&f.path);
        NodeFiles {
            diffs: segs.iter().map(|s| path(&s.diffs)).collect(),
            fills: segs.iter().map(|s| path(&s.fills)).collect(),
            statuses: segs
                .iter()
                .filter_map(|s| s.statuses.as_ref().map(path))
                .collect(),
            checkpoints: m
                .checkpoints
                .iter()
                .map(|c| self.dir.join(&c.path))
                .collect(),
            heights: Some(m.checkpoints.iter().map(|c| c.height).collect()),
        }
    }

    /// The checkpoint intervals, as windows to load one at a time.
    #[must_use]
    pub fn segments(&self) -> Vec<Window> {
        self.manifest
            .segments
            .iter()
            .map(|s| Window {
                from_block: Some(s.from),
                to_block: Some(s.to),
            })
            .collect()
    }

    /// Replay every coin through every checkpoint interval, one interval
    /// at a time, and require the book to equal each checkpoint exactly.
    /// Markets come from [`Self::market`] unless given.
    ///
    /// # Errors
    ///
    /// [`SourceError`] on a read error or a market without `szDecimals`;
    /// a checkpoint mismatch is [`SourceError::Missing`] naming it.
    pub fn verify(&self, markets: Option<&[Market]>) -> Result<Vec<Verified>, SourceError> {
        let owned;
        let ms = if let Some(ms) = markets {
            ms
        } else {
            owned = self
                .manifest
                .coins
                .iter()
                .map(|c| self.market(c))
                .collect::<Result<Vec<_>, _>>()?;
            &owned
        };
        let mut out: Vec<Verified> = ms
            .iter()
            .map(|m| Verified {
                coin: m.coin.clone(),
                checkpoints_matched: 0,
                events: 0,
            })
            .collect();
        for w in self.segments() {
            let loaded = self.load_many(ms, w)?;
            for (v, l) in out.iter_mut().zip(&loaded) {
                l.verify(crate::replay::ReplayConfig::default())
                    .map_err(|e| {
                        SourceError::Missing(format!(
                            "{} blocks {}..={}: {e}",
                            v.coin,
                            w.from_block.unwrap_or(0),
                            w.to_block.unwrap_or(0)
                        ))
                    })?;
                if let Loaded::Node { checkpoints, .. } = l {
                    v.checkpoints_matched += checkpoints.len() as u64 - 1;
                }
                v.events += l.events().len() as u64;
            }
        }
        Ok(out)
    }

    /// Record a [`Self::verify`] result in the manifest.
    ///
    /// # Errors
    ///
    /// [`ExtractError::Io`] when the manifest cannot be written.
    pub fn record(&mut self, verified: Vec<Verified>) -> Result<(), ExtractError> {
        self.manifest.verified = verified;
        write_manifest(&self.dir, &self.manifest)
    }
}

impl Source for Archive {
    fn load(&self, m: &Market, w: Window) -> Result<Loaded, SourceError> {
        let mut all = self.load_many(std::slice::from_ref(m), w)?;
        Ok(all.swap_remove(0))
    }

    fn load_many(&self, ms: &[Market], w: Window) -> Result<Vec<Loaded>, SourceError> {
        if let Some(m) = ms.iter().find(|m| !self.manifest.coins.contains(&m.coin)) {
            return Err(SourceError::Missing(format!(
                "{} is not in this archive (it has {})",
                m.coin,
                self.manifest.coins.join(", ")
            )));
        }
        let w = Window {
            from_block: w.from_block.or(Some(self.manifest.from_block)),
            to_block: w.to_block.or(Some(self.manifest.to_block)),
        };
        self.files(w).load_many(ms, w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_events_by_coin() {
        let mut out = Vec::new();
        let coins = vec!["SOL".to_owned()];
        let line = r#"{"local_time":"t","block_time":"b","block_number":7,"events":[{"coin":"BTC","x":1},{"coin":"SOL","x":2}]}"#;
        let r = cut_line(Stream::Diffs, line, &coins, &mut out).unwrap();
        assert_eq!(r, (7, 2, 1));
        assert_eq!(
            String::from_utf8(out.clone()).unwrap(),
            r#"{"local_time":"t","block_time":"b","block_number":7,"events":[{"coin":"SOL","x":2}]}"#
        );
        let fills = r#"{"local_time":"t","block_time":"b","block_number":8,"events":[["0xa",{"coin":"SOL"}],["0xb",{"coin":"ETH"}]]}"#;
        assert_eq!(
            cut_line(Stream::Fills, fills, &coins, &mut out).unwrap(),
            (8, 2, 1)
        );
        let st = r#"{"local_time":"t","block_time":"b","block_number":9,"events":[{"status":"open","order":{"coin":"ETH"}}]}"#;
        assert_eq!(
            cut_line(Stream::Statuses, st, &coins, &mut out).unwrap(),
            (9, 1, 0)
        );
        assert!(out.ends_with(b"\"events\":[]}"));
    }

    #[test]
    fn plans_ranges() {
        let cks: Vec<(u64, PathBuf)> = [100, 200, 300]
            .iter()
            .map(|&h| (h, PathBuf::new()))
            .collect();
        let o = |f, t| Options {
            coins: vec![],
            from_block: f,
            to_block: t,
            sz_decimals: BTreeMap::new(),
        };
        assert_eq!(plan(&cks, &o(None, None)).unwrap(), (0, vec![1, 2]));
        assert_eq!(plan(&cks, &o(Some(150), Some(250))).unwrap(), (0, vec![1]));
        assert_eq!(plan(&cks, &o(Some(201), None)).unwrap(), (1, vec![2]));
        assert!(plan(&cks, &o(Some(100), None)).is_err());
        assert!(plan(&cks, &o(Some(301), None)).is_err());
        assert!(plan(&cks, &o(None, Some(199))).is_err());
    }
}
