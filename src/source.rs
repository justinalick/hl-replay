//! One way in for every data source: point hyperghost at your node's data
//! directory, at a set of node-format files (your own or a vendor's), or
//! at the Oxford L4 files, and get the same verified replay.
//!
//! ```no_run
//! use hyperghost::node::verified_replay;
//! use hyperghost::num::Scale;
//! use hyperghost::replay::ReplayConfig;
//! use hyperghost::source::{Market, NodeDir, Source, Window};
//!
//! let node = NodeDir::new("/home/me/hl/data", "/home/me/l4_checkpoints");
//! let sol = Market::perp("SOL", 2);
//! let loaded = node.load(&sol, Window::default()).unwrap();
//! let window = loaded.verify(ReplayConfig::default()).unwrap();
//! ```
//!
//! Every adapter loads one market at a time; [`Source::load_many`] reads
//! the files once for several. [`Loaded::verify`] is the only way to a
//! replay: node data must match every checkpoint inside it, Oxford data
//! its order statuses and trades.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::check::WindowReader;
use crate::event::Event;
use crate::node::{self, Checkpoint, NodeData, NodeError, NodeReader};
use crate::num::Scale;
use crate::oxford::{self, Joined, StatusRecord};
use crate::reconcile::{Reconciled, Violation};
use crate::replay::ReplayConfig;

pub use crate::market::Market;

/// Blocks to load. `from_block` picks the seeding checkpoint: the last one
/// at or before `from_block - 1` (the first one when unset). Both ends are
/// inclusive; unset means as far as the files go.
///
/// For node data with no `to_block`, the load ends at the last checkpoint
/// every stream reaches: checkpoints after the end of the files (one
/// written before its hour was flushed, say) are left out and listed in
/// [`crate::node::NodeReport::checkpoints_beyond_data`]. Only files read
/// cleanly to their end, holding no block after the first one missing,
/// allow this; a gap or a damaged file is an error. Every stream is still
/// checked for gaps and conflicting copies up to the last checkpoint
/// found. With a `to_block`, data that stops before it is an error.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Window {
    /// First block wanted.
    pub from_block: Option<u64>,
    /// Last block wanted.
    pub to_block: Option<u64>,
}

/// Errors from finding or reading a source's files.
#[derive(Debug)]
pub enum SourceError {
    /// Reading a file failed.
    Node(NodeError),
    /// Reading an Oxford file failed.
    Oxford(oxford::IngestError),
    /// The files needed are not there, or do not fit together.
    Missing(String),
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Node(e) => write!(f, "{e}"),
            Self::Oxford(e) => write!(f, "{e}"),
            Self::Missing(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for SourceError {}

impl From<NodeError> for SourceError {
    fn from(e: NodeError) -> Self {
        Self::Node(e)
    }
}

impl From<std::io::Error> for SourceError {
    fn from(e: std::io::Error) -> Self {
        Self::Node(NodeError::Io(e))
    }
}

fn missing(msg: impl Into<String>) -> SourceError {
    SourceError::Missing(msg.into())
}

/// One market's data, read and not yet checked.
#[derive(Debug)]
pub enum Loaded {
    /// Node-format events and the checkpoints that seed and check them.
    Node {
        /// Events and counts.
        data: NodeData,
        /// Seed first, then the checkpoints to compare against.
        checkpoints: Vec<Checkpoint>,
    },
    /// An Oxford window, checked against its statuses and trades.
    Oxford {
        /// Joined events.
        joined: Joined,
        /// Order statuses.
        statuses: Vec<StatusRecord>,
        /// Scale.
        scale: Scale,
    },
}

impl Loaded {
    /// Reconcile, and return a replay that only a check can make.
    ///
    /// # Errors
    ///
    /// The first [`Violation`]: a checkpoint mismatch, a window nothing
    /// checked, or (Oxford) an event that disagrees with its status.
    pub fn verify(&self, cfg: ReplayConfig) -> Result<Reconciled<'_>, Violation> {
        match self {
            Self::Node { data, checkpoints } => {
                node::verified_replay(data, checkpoints, cfg).map(|(r, _)| r)
            }
            Self::Oxford {
                joined,
                statuses,
                scale,
            } => crate::reconcile::verified_replay(joined, statuses, *scale, cfg),
        }
    }

    /// Events in execution order.
    #[must_use]
    pub fn events(&self) -> &[Event] {
        match self {
            Self::Node { data, .. } => &data.events,
            Self::Oxford { joined, .. } => &joined.events,
        }
    }
}

/// A data source.
pub trait Source {
    /// Load one market for `w`.
    ///
    /// # Errors
    ///
    /// [`SourceError`] when files are missing, malformed or do not fit.
    fn load(&self, m: &Market, w: Window) -> Result<Loaded, SourceError>;

    /// Load one result per market in input order, including repeats.
    /// Adapters that can read the files once do.
    ///
    /// # Errors
    ///
    /// As [`Self::load`].
    fn load_many(&self, ms: &[Market], w: Window) -> Result<Vec<Loaded>, SourceError> {
        ms.iter().map(|m| self.load(m, w)).collect()
    }
}

/// Node-format files named one by one: your node's, or a vendor archive of
/// node output (hourly `.zst` files read as they are). Diffs and fills are
/// lists of consecutive hourly files, in order; statuses are optional.
/// Checkpoints are `hl-node compute-l4-snapshots` files named by height
/// (or with `heights`), or info-server `l4Snapshots` files.
#[derive(Clone, Debug, Default)]
pub struct NodeFiles {
    /// Raw book diff files, in order.
    pub diffs: Vec<PathBuf>,
    /// Fill files covering the same blocks.
    pub fills: Vec<PathBuf>,
    /// Order status files, if any.
    pub statuses: Vec<PathBuf>,
    /// Checkpoint files.
    pub checkpoints: Vec<PathBuf>,
    /// Heights of the checkpoints, when their names do not carry them.
    pub heights: Option<Vec<u64>>,
}

impl NodeFiles {
    fn read_checkpoints(
        &self,
        markets: &[(&str, Scale)],
    ) -> Result<Vec<Vec<Checkpoint>>, SourceError> {
        if markets.is_empty() {
            return Ok(Vec::new());
        }
        if let Some(h) = &self.heights {
            if h.len() != self.checkpoints.len() {
                return Err(missing("give one height per checkpoint"));
            }
        }
        let mut cks: Vec<Vec<Checkpoint>> = markets
            .iter()
            .map(|_| Vec::with_capacity(self.checkpoints.len()))
            .collect();
        for (i, p) in self.checkpoints.iter().enumerate() {
            let h = self
                .heights
                .as_ref()
                .map(|h| h[i])
                .or_else(|| height_in_name(p));
            let loaded = node::read_checkpoint_markets(p, markets.iter().copied(), h)?;
            for (slot, checkpoint) in cks.iter_mut().zip(loaded) {
                slot.push(checkpoint);
            }
        }
        for slot in &mut cks {
            slot.sort_by_key(|c| c.height);
        }
        Ok(cks)
    }
}

/// Keep the seed for `w` (last checkpoint at or before `from - 1`) and the
/// ones after it up to `to`.
fn pick(mut cks: Vec<Checkpoint>, w: Window) -> Result<Vec<Checkpoint>, SourceError> {
    let seed_at = match w.from_block {
        Some(f) => cks
            .iter()
            .rposition(|c| c.height < f)
            .ok_or_else(|| missing(format!("no checkpoint before block {f}")))?,
        None => 0,
    };
    if cks.is_empty() {
        return Err(missing("no checkpoint: node data needs one to start from"));
    }
    // rposition picks the last copy. Include all copies of the seed
    // so file ordering cannot hide a different starting queue.
    let seed_height = cks[seed_at].height;
    let mut out = cks.split_off(cks.partition_point(|c| c.height < seed_height));
    if let Some(t) = w.to_block {
        out.retain(|c| c.height <= t);
    }
    for pair in out.windows(2) {
        if pair[0].height == pair[1].height && pair[0] != pair[1] {
            return Err(missing(format!(
                "conflicting checkpoints at height {}",
                pair[0].height
            )));
        }
    }
    out.dedup();
    let seed = out
        .first()
        .ok_or_else(|| missing("no checkpoint in the requested range"))?;
    if seed.height == u64::MAX {
        return Err(missing("no block can follow the seed checkpoint"));
    }
    Ok(out)
}

impl Source for NodeFiles {
    fn load(&self, m: &Market, w: Window) -> Result<Loaded, SourceError> {
        let mut all = self.load_many(std::slice::from_ref(m), w)?;
        Ok(all.swap_remove(0))
    }

    fn load_many(&self, ms: &[Market], w: Window) -> Result<Vec<Loaded>, SourceError> {
        if self.diffs.is_empty() || self.fills.is_empty() {
            return Err(missing("node data needs diff files and fill files"));
        }
        let coins: Vec<(&str, Scale)> = ms.iter().map(|m| (m.coin.as_str(), m.scale)).collect();
        let mut cks = self
            .read_checkpoints(&coins)?
            .into_iter()
            .map(|set| pick(set, w))
            .collect::<Result<Vec<_>, _>>()?;
        // One reader for all markets: start after the earliest seed.
        let start = cks.iter().map(|c| c[0].height + 1).min();
        if cks.iter().any(|c| Some(c[0].height + 1) != start) {
            return Err(missing(
                "the markets' seeding checkpoints are at different heights: load them apart",
            ));
        }
        // Read to the asked end, or to the last checkpoint: blocks after it
        // could not be verified anyway. `WindowReader` passes each block of
        // the window once, in order, so a node that restarted and rewrote
        // blocks (node issue 136) still loads; differing copies or a gap
        // are errors.
        let from = start.unwrap_or(0);
        let mut beyond: Vec<u64> = Vec::new();
        let last = |cks: &[Vec<Checkpoint>]| {
            w.to_block
                .or_else(|| cks.iter().filter_map(|c| c.last().map(|c| c.height)).max())
                .unwrap_or(0)
        };
        // A shortened window still checks every stream for gaps and
        // conflicting copies up to the full window's end (review finding
        // R2, 2026-12-21).
        let full = last(&cks);
        loop {
            let to = last(&cks);
            let window = |files: &[PathBuf]| {
                WindowReader::new(files, from, to)
                    .scan_to(full)
                    .into_buf_read()
            };
            let (mut diffs, mut fills) = (window(&self.diffs), window(&self.fills));
            let mut statuses = (!self.statuses.is_empty()).then(|| window(&self.statuses));
            let read = (|| {
                let mut reader = NodeReader::for_markets(&coins).blocks(start, Some(to));
                if let Some(st) = statuses.as_mut() {
                    reader = reader.statuses(st)?;
                }
                reader.read_many(&mut diffs, &mut fills)
            })();
            let err = match read {
                Ok(data) => {
                    return Ok(data
                        .into_iter()
                        .zip(cks)
                        .map(|(mut data, checkpoints)| {
                            data.report.checkpoints_beyond_data.clone_from(&beyond);
                            Loaded::Node { data, checkpoints }
                        })
                        .collect());
                }
                Err(e) => e,
            };
            // With no end asked, files that end cleanly before the last
            // checkpoint end the window at the last checkpoint every
            // stream reaches. Anything else, a damaged file included, is
            // an error, as is any shortfall before an asked end.
            let ran_out = [Some(&diffs), Some(&fills), statuses.as_ref()]
                .into_iter()
                .flatten()
                .filter_map(|r| r.get_ref().ran_out())
                .min();
            let (None, Some(missing)) = (w.to_block, ran_out) else {
                return Err(err.into());
            };
            let mut dropped = false;
            for c in &mut cks {
                while c.len() > 1 && c.last().is_some_and(|c| c.height >= missing) {
                    let h = c.pop().expect("more than one").height;
                    dropped = true;
                    if !beyond.contains(&h) {
                        beyond.push(h);
                    }
                }
            }
            if !dropped || cks.iter().any(|c| c.len() < 2) {
                return Err(err.into());
            }
            beyond.sort_unstable();
        }
    }
}

/// The block height in a file name: its last run of six or more digits.
#[must_use]
pub fn height_in_name(p: &Path) -> Option<u64> {
    let name = p.file_name()?.to_string_lossy();
    name.split(|c: char| !c.is_ascii_digit())
        .rfind(|d| d.len() >= 6)
        .and_then(|d| d.parse().ok())
}

/// A file in a checkpoint directory that is probably meant as one: an L4
/// book's extensions, and not this crate's archive manifest or saved market
/// metadata.
fn looks_like_checkpoint(p: &Path) -> bool {
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let ext_ok = [".json", ".json.gz", ".json.zst", ".parquet", ".rmp"]
        .iter()
        .any(|e| name.ends_with(e));
    let other = name.starts_with("hyperghost-archive")
        || name.starts_with("hl-replay-archive")
        || name.starts_with("meta")
        || name.starts_with("perpdexs");
    ext_ok && !other
}

/// Your node's data directory (`~/hl/data`), run with
/// `--write-raw-book-diffs --write-fills --batch-by-block` (and
/// `--write-order-statuses` for exact order types), plus a directory of
/// L4 checkpoints from `hl-node compute-l4-snapshots`, named by height.
/// Hourly files are found under `node_raw_book_diffs_by_block/hourly/`
/// (or `node_raw_book_diffs/hourly/`), and so on, plain, `.gz` or `.zst`;
/// the hours whose first blocks fall in the window, and one hour on each
/// side, are read and checked for rewinds into it (see [`NodeDir::files`];
/// list every hour in a [`NodeFiles`] to check them all). A directory without that
/// layout is searched for files named by stream (`*raw_book_diffs*`,
/// `*node_fills*`, `*order_statuses*`), as `hyperghost check` reads it.
#[derive(Clone, Debug)]
pub struct NodeDir {
    /// The node's data directory.
    pub root: PathBuf,
    /// Directory of checkpoint files.
    pub checkpoints: PathBuf,
}

impl NodeDir {
    /// A node data directory and a checkpoint directory.
    pub fn new(root: impl Into<PathBuf>, checkpoints: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            checkpoints: checkpoints.into(),
        }
    }

    /// The hourly files of one stream, oldest first, or none.
    fn hours(&self, stream: &str) -> Result<Vec<PathBuf>, SourceError> {
        let mut files = Vec::new();
        for name in [format!("node_{stream}_by_block"), format!("node_{stream}")] {
            let dir = self.root.join(name).join("hourly");
            if !dir.try_exists()? {
                continue;
            }
            let hours = hourly_files(&dir)?;
            if !files.is_empty() && !hours.is_empty() {
                return Err(missing(format!(
                    "ambiguous stream: both node_{stream}_by_block/hourly and node_{stream}/hourly contain files, specify the ordered files explicitly"
                )));
            }
            files.extend(hours);
        }
        Ok(files)
    }

    /// Discover the ordered stream files and checkpoints for window `w`.
    /// In the hourly layout, only the hours whose first blocks place them in
    /// the window are kept, plus one neighbouring hour on each side. A node
    /// restart can repeat a block in a nearby hour even when the first
    /// heights of all files increase, so the neighbours are checked for
    /// conflicting copies too. A restart that rewrites a window block more
    /// than one hour later goes unseen: to check every hour, list the files
    /// in a [`NodeFiles`] yourself.
    ///
    /// # Errors
    ///
    /// [`SourceError`] when a stream is missing or a file cannot be read.
    pub fn files(&self, w: Window) -> Result<NodeFiles, SourceError> {
        self.discover(w, true)
    }

    #[cfg(feature = "cli")]
    pub(crate) fn latency_files(&self, w: Window) -> Result<NodeFiles, SourceError> {
        self.discover(w, false)
    }

    fn discover(&self, w: Window, for_replay: bool) -> Result<NodeFiles, SourceError> {
        let listed: Vec<PathBuf> = std::fs::read_dir(&self.checkpoints)
            .map_err(|e| crate::node::io_at(&self.checkpoints, e))?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(|e| e.path())
            .filter(|p| {
                !staged(p)
                    && p.is_file()
                    && crate::check::Stream::of_path(Path::new(p.file_name().unwrap_or_default()))
                        .is_none()
                    && !crate::priority::is_replica_cmds(p)
            })
            .collect();
        // A checkpoint's height comes from its name. One with no height in
        // its name (an info-server snapshot saved as `latest.json`) would
        // otherwise be skipped without a word.
        if let Some(p) = listed
            .iter()
            .find(|p| height_in_name(p).is_none() && looks_like_checkpoint(p))
        {
            return Err(missing(format!(
                "{}: no block height in the file name, so it can't be used as a checkpoint; \
                 rename it to its height (e.g. 1260160000.json), or move it out of {}",
                p.display(),
                self.checkpoints.display()
            )));
        }
        let mut checkpoints: Vec<PathBuf> = listed
            .into_iter()
            .filter(|p| height_in_name(p).is_some())
            .collect();
        checkpoints.sort_by_key(|p| height_in_name(p));
        let mut diffs = self.hours("raw_book_diffs")?;
        let mut fills = self.hours("fills")?;
        let mut statuses = self.hours("order_statuses")?;
        let found = crate::check::find(&self.root, None)?;
        let hourly_layout = !(diffs.is_empty() && fills.is_empty() && statuses.is_empty());
        if hourly_layout {
            // Loose copies alongside hourly streams have no well-defined
            // replay order. Do not silently discard a possible conflict.
            let hourly: std::collections::HashSet<_> =
                diffs.iter().chain(&fills).chain(&statuses).collect();
            if let Some(extra) = found
                .diffs
                .iter()
                .chain(&found.fills)
                .chain(&found.statuses)
                .find(|path| !hourly.contains(path))
            {
                return Err(missing(format!(
                    "ambiguous stream: {} is outside the hourly layout, specify the ordered files explicitly",
                    extra.display()
                )));
            }
        } else {
            // Not the node's layout: a flat copy (a vendor's, or the
            // bundled fixture), found the way `check` and `extract` find
            // it.
            (diffs, fills, statuses) = (found.diffs, found.fills, found.statuses);
        }
        if diffs.is_empty() || (for_replay && fills.is_empty()) {
            return Err(missing(format!(
                "{}: no raw book diffs or fills found (run the node with \
                 --write-raw-book-diffs --write-fills --batch-by-block)",
                self.root.display()
            )));
        }
        if hourly_layout {
            // The seed decides the first block needed; the asked end, or
            // the last checkpoint, the last.
            let heights = || checkpoints.iter().filter_map(|p| height_in_name(p));
            let (first, last) = if for_replay {
                let first = match w.from_block {
                    Some(f) => heights().filter(|&h| h < f).max(),
                    None => heights().next(),
                }
                .and_then(|h| h.checked_add(1));
                (first, w.to_block.or_else(|| heights().max()))
            } else {
                // Latency measurements need neither a seed nor a closing
                // checkpoint. Keep open bounds open even on a recording
                // that has checkpoints for only part of its history.
                (w.from_block, w.to_block)
            };
            diffs = near_window(diffs, first, last)?;
            fills = near_window(fills, first, last)?;
            statuses = near_window(statuses, first, last)?;
        }
        Ok(NodeFiles {
            diffs,
            fills,
            statuses,
            checkpoints,
            heights: None,
        })
    }
}

/// The first block number in a node file, or `None` for an empty file.
fn first_block(p: &Path) -> Result<Option<u64>, SourceError> {
    #[derive(serde::Deserialize)]
    struct Head {
        block_number: u64,
    }
    // A plain file can still be growing: the node may have written only
    // part of the new hour's first line (review finding, 2026-12-23).
    let may_grow = !p
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gz") || e.eq_ignore_ascii_case("zst"));
    let mut r = node::open(p)?;
    let mut line = Vec::new();
    loop {
        line.clear();
        if std::io::BufRead::read_until(&mut r, b'\n', &mut line)? == 0 {
            return Ok(None);
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        return match serde_json::from_slice::<Head>(&line) {
            Ok(h) => Ok(Some(h.block_number)),
            // Cut off mid-write: no block of it is readable yet, so it
            // holds none, as an empty file does.
            Err(_) if may_grow && line.last() != Some(&b'\n') => Ok(None),
            Err(e) => Err(missing(format!("{}: {e}", p.display()))),
        };
    }
}

/// The hourly files whose first blocks place them in `from..=to`, plus one
/// non-empty neighbour on each side. Without a restart, a file ends where
/// the next begins; the neighbours catch a restart that repeats a block
/// across one hour boundary. Empty files hold no blocks and are dropped.
fn near_window(
    files: Vec<PathBuf>,
    from: Option<u64>,
    to: Option<u64>,
) -> Result<Vec<PathBuf>, SourceError> {
    let mut nonempty = Vec::with_capacity(files.len());
    for f in files {
        if let Some(s) = first_block(&f)? {
            nonempty.push((s, f));
        }
    }
    let n = nonempty.len();
    // `lo`: the first file not ended before `from` (the next one starts
    // after it). `hi`: one past the last file starting at or before `to`.
    let lo = from.map_or(0, |f| {
        (0..n)
            .find(|&i| nonempty.get(i + 1).is_none_or(|(next, _)| *next > f))
            .unwrap_or(n)
    });
    let hi = to.map_or(n, |t| {
        nonempty
            .iter()
            .rposition(|(s, _)| *s <= t)
            .map_or(0, |i| i + 1)
    });
    let (lo, hi) = (lo.saturating_sub(1), (hi + 1).min(n));
    Ok(nonempty
        .into_iter()
        .take(hi)
        .skip(lo)
        .map(|(_, f)| f)
        .collect())
}

impl NodeDir {
    /// The windows between consecutive checkpoints inside `w`, each one
    /// verified at its end. Load them one after another with
    /// [`Source::load`] to rebuild a long range in bounded memory: one
    /// checkpoint interval (10,000 blocks on a node) is held at a time,
    /// and each window starts from the checkpoint the last one was
    /// checked against.
    ///
    /// # Errors
    ///
    /// [`SourceError`] when the directory cannot be read or `w` holds
    /// fewer than two checkpoints.
    pub fn segments(&self, w: Window) -> Result<Vec<Window>, SourceError> {
        let mut hs: Vec<u64> = self
            .files(w)?
            .checkpoints
            .iter()
            .filter_map(|p| height_in_name(p))
            .collect();
        hs.sort_unstable();
        hs.dedup();
        let first = match w.from_block {
            Some(f) => hs
                .iter()
                .rposition(|&h| h < f)
                .ok_or_else(|| missing(format!("no checkpoint before block {f}")))?,
            None => 0,
        };
        let hs: Vec<u64> = hs[first..]
            .iter()
            .copied()
            .filter(|&h| w.to_block.is_none_or(|t| h <= t))
            .collect();
        if hs.len() < 2 {
            return Err(missing(
                "fewer than two checkpoints in the range: nothing could be verified",
            ));
        }
        Ok(hs
            .windows(2)
            .map(|p| Window {
                from_block: Some(p[0] + 1),
                to_block: Some(p[1]),
            })
            .collect())
    }
}

impl Source for NodeDir {
    fn load(&self, m: &Market, w: Window) -> Result<Loaded, SourceError> {
        self.files(w)?.load(m, w)
    }

    fn load_many(&self, ms: &[Market], w: Window) -> Result<Vec<Loaded>, SourceError> {
        self.files(w)?.load_many(ms, w)
    }
}

/// As in live discovery, the node's files become visible on rename.
/// Explicit paths still work, including those provided to `NodeFiles`.
pub(crate) fn staged(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().ends_with(".tmp"))
}

pub(crate) fn hour_number(path: &Path) -> Option<u32> {
    path.file_name()?.to_str()?.split('.').next()?.parse().ok()
}

/// `hourly/{date}/{hour}[.ext]`, in time order.
fn hourly_files(dir: &Path) -> Result<Vec<PathBuf>, SourceError> {
    let mut out = Vec::new();
    let mut days: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| crate::node::io_at(dir, e))?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    days.sort();
    for day in days {
        let mut hours: Vec<(u32, PathBuf)> = std::fs::read_dir(&day)?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(|e| e.path())
            .filter(|p| !staged(p))
            .filter_map(|p| Some((hour_number(&p)?, p)))
            .collect();
        hours.sort();
        out.extend(hours.into_iter().map(|(_, p)| p));
    }
    Ok(out)
}

/// One Oxford L4 hour: book diffs, order statuses and trades.
#[derive(Clone, Debug)]
pub struct OxfordFiles {
    /// `*_book_diffs.jsonl.gz`.
    pub diffs: PathBuf,
    /// `*_order_statuses.bin.gz`.
    pub statuses: PathBuf,
    /// `*_trades.jsonl.gz`.
    pub trades: PathBuf,
}

impl Source for OxfordFiles {
    fn load(&self, m: &Market, w: Window) -> Result<Loaded, SourceError> {
        if w != Window::default() {
            return Err(missing(
                "Oxford files load as whole hours: leave the window unset",
            ));
        }
        let oxford::Parsed {
            diffs,
            statuses,
            trades,
        } = oxford::read_window(
            &[&self.diffs],
            &[&self.statuses],
            &[&self.trades],
            &m.coin,
            m.scale,
        )
        .map_err(SourceError::Oxford)?;
        let joined = oxford::join(&diffs, &statuses, &trades, m.scale);
        Ok(Loaded::Oxford {
            joined,
            statuses,
            scale: m.scale,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recording_with_staging_files() -> (tempfile::TempDir, NodeDir) {
        let tmp = tempfile::tempdir().unwrap();
        let node = NodeDir::new(tmp.path(), tmp.path().join("ck"));
        std::fs::create_dir(&node.checkpoints).unwrap();
        for name in ["123456.json", "123457.json", "123458.json.tmp"] {
            std::fs::write(node.checkpoints.join(name), r#"[["SOL",[[],[]]]]"#).unwrap();
        }
        for stream in ["fills", "raw_book_diffs"] {
            let day = node
                .root
                .join(format!("node_{stream}_by_block/hourly/20270101"));
            std::fs::create_dir_all(&day).unwrap();
            for (name, h) in [("9", 123_457), ("10.tmp", 123_458)] {
                let line = format!(
                    r#"{{"block_time":"2027-01-01T09:59:59","block_number":{h},"events":[]}}"#
                );
                std::fs::write(day.join(name), line + "\n").unwrap();
            }
        }
        (tmp, node)
    }

    #[test]
    fn checker_skips_staged_files_only_in_directory_discovery() {
        let (_tmp, node) = recording_with_staging_files();
        let found = crate::check::find(&node.root, Some(&node.checkpoints)).unwrap();
        assert_eq!(found.checkpoints.len(), 2);
        assert_eq!(found.diffs.len(), 1);
        assert_eq!(found.fills.len(), 1);
        let tmp = found.fills[0].with_file_name("10.tmp");
        assert_eq!(
            crate::check::find(&tmp, None).unwrap().fills,
            std::slice::from_ref(&tmp)
        );
        let backup = tmp.with_file_name("10.backup");
        std::fs::rename(&tmp, &backup).unwrap();
        let checked = crate::check::check_with(&node.root, Some(&node.checkpoints)).unwrap();
        assert_eq!(checked.checkpoints.len(), 2);
        assert_eq!(
            checked.streams.iter().map(|s| s.files.len()).sum::<usize>(),
            3
        );
    }

    #[test]
    fn directory_skips_staged_hours() {
        let (_tmp, node) = recording_with_staging_files();
        let files = node.files(Window::default()).unwrap();
        assert_eq!(files.diffs.len(), 1);
        assert_eq!(files.fills.len(), 1);
        for path in [&files.diffs[0], &files.fills[0]] {
            std::fs::rename(path.with_file_name("10.tmp"), path.with_file_name("10")).unwrap();
        }
        let files = node.files(Window::default()).unwrap();
        assert_eq!(files.diffs.len(), 2);
        assert_eq!(files.fills.len(), 2);
    }

    #[test]
    fn directory_skips_staged_checkpoints() {
        let (_tmp, node) = recording_with_staging_files();
        assert_eq!(node.files(Window::default()).unwrap().checkpoints.len(), 2);
        std::fs::rename(
            node.checkpoints.join("123458.json.tmp"),
            node.checkpoints.join("123458.json"),
        )
        .unwrap();
        assert_eq!(node.files(Window::default()).unwrap().checkpoints.len(), 3);
    }

    #[test]
    fn repeated_markets_keep_their_place_and_scale() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            path
        };
        let stream = |name: &str, events: &str| {
            write(
                name,
                &format!(
                    r#"{{"block_time":"2026-12-16T19:00:00","block_number":101,"events":[{events}]}}"#
                ),
            )
        };
        let diffs = stream(
            "diffs",
            concat!(
                r#"{"oid":1,"coin":"SOL","side":"B","px":"10","raw_book_diff":{"new":{"sz":"2"}}},"#,
                r#"{"oid":1,"coin":"SOL","side":"B","px":"10","raw_book_diff":{"update":{"origSz":"2","newSz":"1"}}}"#
            ),
        );
        let fills = stream(
            "fills",
            r#"["u",{"coin":"SOL","oid":1,"sz":"1","crossed":false,"tid":5}]"#,
        );
        let statuses = stream(
            "statuses",
            r#"{"status":"open","order":{"coin":"SOL","oid":1,"tif":"Alo"}}"#,
        );
        let seed = write("seed", r#"[["SOL",[[],[]]],["BTC",[[],[]]]]"#);
        let end = write(
            "end",
            r#"[["SOL",[[{"side":"B","limitPx":"10","sz":"1","oid":1,"isTrigger":false}],[]]],["BTC",[[],[]]]]"#,
        );
        let recording = NodeFiles {
            diffs: vec![diffs],
            fills: vec![fills],
            statuses: vec![statuses],
            checkpoints: vec![seed, end],
            heights: Some(vec![100, 101]),
        };
        let markets = [
            Market::perp("SOL", 2),
            Market::perp("SOL", 3),
            Market::perp("BTC", 5),
        ];
        let loaded = recording.load_many(&markets, Window::default()).unwrap();
        assert_eq!(loaded.len(), markets.len());
        for (l, m) in loaded.iter().zip(markets) {
            let Loaded::Node { data, checkpoints } = l else {
                unreachable!()
            };
            let Loaded::Node {
                data: single,
                checkpoints: expected,
            } = recording.load(&m, Window::default()).unwrap()
            else {
                unreachable!()
            };
            assert_eq!(checkpoints, &expected);
            assert_eq!(data.events, single.events);
            assert_eq!(data.blocks, single.blocks);
            assert_eq!(data.report, single.report);
            assert_eq!(data.paid_taker_blocks, single.paid_taker_blocks);
            assert_eq!(data.paid_takers, single.paid_takers);
            l.verify(ReplayConfig::default()).unwrap();
            assert_eq!(data.coin, m.coin);
            assert_eq!(data.scale, m.scale);
            if m.coin == "SOL" {
                assert_eq!(data.report.fills, 1);
                assert_eq!(data.report.adds_tif_guessed, 0);
                assert_eq!(data.events[0].px, m.scale.parse_px("10").unwrap());
            } else {
                assert_eq!(data.events.len(), 0);
            }
        }
    }

    #[test]
    fn invalid_seed_boundaries_return_errors() {
        let checkpoint = |height| Checkpoint {
            height,
            bids: vec![],
            asks: vec![],
        };
        let zero = Window {
            from_block: Some(0),
            to_block: None,
        };
        assert!(pick(vec![checkpoint(0)], zero).is_err());
        let early = Window {
            from_block: None,
            to_block: Some(8),
        };
        assert!(pick(vec![checkpoint(9)], early).is_err());
        assert!(pick(vec![checkpoint(u64::MAX)], Window::default()).is_err());
        assert!(
            pick(
                vec![checkpoint(u64::MAX - 1), checkpoint(u64::MAX)],
                Window::default()
            )
            .is_ok()
        );
    }

    #[cfg(feature = "cli")]
    #[test]
    fn latency_discovery_ignores_checkpoint_bounds() {
        let root = tempfile::tempdir().unwrap();
        let hours = root
            .path()
            .join("node_raw_book_diffs_by_block/hourly/20261216");
        std::fs::create_dir_all(&hours).unwrap();
        std::fs::write(root.path().join("100000.json"), "[]").unwrap();
        for hour in 0..3 {
            let height = 100_001 + hour * 100;
            std::fs::write(
                hours.join(hour.to_string()),
                format!(r#"{{"block_number":{height}}}"#),
            )
            .unwrap();
        }
        let dir = NodeDir::new(root.path(), root.path());
        let inputs = dir.latency_files(Window::default()).unwrap();
        assert_eq!(inputs.diffs.len(), 3);
        assert_eq!(inputs.fills.len(), 0);
        assert!(dir.files(Window::default()).is_err());
    }
}
