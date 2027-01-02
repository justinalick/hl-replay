//! Hyperliquid node output ingest (ROADMAP M26, DESIGN.md section 10.1).
//!
//! Reads the files a non-validator node writes with
//! `--write-raw-book-diffs --write-fills --batch-by-block`: one JSON line per
//! block, `{"local_time", "block_time", "block_number", "events"}`. A replay
//! starts from an L4 checkpoint, either the output of
//! `hl-node compute-l4-snapshots` (`[[coin, [bids, asks]], ...]`) or an info
//! server `fileSnapshot` with `l4Snapshots` (`{"height", "books"}`).
//!
//! A checkpoint at height `H` is the book after block `H`, so the diffs that
//! follow it start at block `H + 1`. [`verified_replay`] seeds the book from
//! the first checkpoint, applies every diff, and requires the book to equal
//! every later checkpoint exactly: the same orders with the same side, price
//! and size, in the same queue order within each level. Any difference is
//! fatal.
//!
//! What each event's [`Class`] is comes from the data where it can:
//!
//! - an add with `insertBefore` is a post-only (ALO) order: [`Class::Maker`];
//! - an add whose order traded as the aggressor in the same block is a GTC
//!   or IOC order: [`Class::Taker`];
//! - with order statuses ([`NodeReader::statuses`]), an add takes its
//!   order's time in force; without them, any other add is taken as
//!   post-only ([`Class::Maker`]): most resting orders are, and a post-only
//!   order never trades with a simulated one, so the guess never invents a
//!   fill. [`NodeReport::adds_tif_guessed`] counts these guesses;
//! - an `update` matched by a maker fill of the same size in its block is a
//!   trade ([`EventKind::Fill`]), with the class of the taker (`Lead` for a
//!   TWAP slice); any other `update` is an [`EventKind::Resize`];
//! - a `remove` right after a fill that emptied the order is
//!   [`RemoveReason::Fill`]; any other `remove` is a cancel
//!   ([`Class::Cancel`]): [`RemoveReason::Cancel`] with statuses that say
//!   `canceled`, [`RemoveReason::SystemCancel`] for other cancel statuses,
//!   and [`RemoveReason::Unknown`] without statuses. A cancel or
//!   unexplained remove followed directly by an add from the same user on
//!   the same side is the first half of a modify, which runs as one action
//!   sorted by the new order: it takes the add's class
//!   ([`NodeReport::modify_halves`]).
//!
//! Classes matter only where a simulated order goes inside a block. The
//! recorded events are already in the order the exchange ran them.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::fmt;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::value::RawValue;

use crate::book::{Book, Snapshot};
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::num::{NumError, Px, Scale, Sz};
use crate::reconcile::{Reconciled, Violation};
use crate::replay::{Replay, ReplayConfig};

/// Errors from node ingest.
#[derive(Debug)]
pub enum NodeError {
    /// Filesystem or decompression failure.
    Io(std::io::Error),
    /// A malformed line or record.
    Record {
        /// Which file.
        file: &'static str,
        /// One-based line number (0 for a checkpoint).
        line: usize,
        /// What was wrong.
        msg: String,
    },
}

impl fmt::Display for NodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "io: {e}"),
            Self::Record { file, line, msg } => write!(f, "{file} line {line}: {msg}"),
        }
    }
}

impl std::error::Error for NodeError {}

impl From<std::io::Error> for NodeError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// The same I/O error with the path it happened at in front, so "No such
/// file or directory" says which file or directory.
#[allow(clippy::needless_pass_by_value)] // called from map_err, which hands over the error
pub(crate) fn io_at(path: &Path, e: std::io::Error) -> std::io::Error {
    std::io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

fn rec(file: &'static str, line: usize, msg: impl fmt::Display) -> NodeError {
    NodeError::Record {
        file,
        line,
        msg: msg.to_string(),
    }
}

/// Open a node file for reading: gzip if the name ends in `.gz`, zstd if
/// it ends in `.zst`, plain otherwise. Decompress `.lz4` files first
/// (`lz4 -d`).
///
/// A `.zst` file is read to its end, frame after frame, as `zstd -d` reads
/// it: one frame as `zstd` writes, several as `pzstd` or `cat a.zst b.zst`
/// write, and skippable frames are skipped. Each frame's content checksum
/// (written by `zstd` unless `--no-check`) is compared when the frame's
/// last byte is returned; a frame without one is read unchecked. A frame
/// that declares its content size must decode to exactly that many bytes,
/// and windows up to 2^27 bytes (128 MiB) are read in any frame, as
/// `zstd -d` reads them without `--long` (audit finding R3). Any decoding
/// problem (a checksum or content size that does not match, a damaged
/// block, a window over 128 MiB, a frame or checksum cut short, bytes
/// after the last frame that are not a frame, an empty file) is an
/// [`std::io::Error`] of kind
/// [`InvalidData`](std::io::ErrorKind::InvalidData) that names the file
/// and the frame (counted from 1, skippable frames included), never a
/// silent end of data. A bad first frame header fails here, as
/// [`NodeError::Io`]; later ones fail on read.
///
/// A compressed file is held to a limit while it is read: when the part
/// read so far has unpacked to more than 64 MiB plus 200 times its own
/// compressed size (real files: under 30 times throughout), the read
/// fails, as `InvalidData`, and so does every later one. The limit is on
/// every leading part of the file, not on the file as a whole: one that
/// starts with a long run of one byte can be refused though all of it
/// unpacks to less. Decompress such a file first.
///
/// # Errors
///
/// Returns the I/O error if the file cannot be opened, a record error for
/// `.lz4`, and the `InvalidData` error above for a `.zst` file whose
/// first frame header is missing, damaged or not zstd.
pub fn open(path: impl AsRef<Path>) -> Result<Box<dyn BufRead>, NodeError> {
    let path = path.as_ref();
    open_file(std::fs::File::open(path).map_err(|e| io_at(path, e))?, path)
}

/// [`open`] for a file already open: `path` names it, picks the format
/// and goes into messages. For a reader that must decode the very bytes
/// it checked (live prevalidation, audit finding R4b).
pub(crate) fn open_file(f: std::fs::File, path: &Path) -> Result<Box<dyn BufRead>, NodeError> {
    open_within(f, path, crate::unpack::LIMIT)
}

fn open_within(
    f: std::fs::File,
    path: &Path,
    limit: crate::unpack::Limit,
) -> Result<Box<dyn BufRead>, NodeError> {
    use crate::unpack::limited;
    let name = path.to_string_lossy();
    if name.ends_with(".lz4") {
        return Err(rec(
            "open",
            0,
            format!("{name}: decompress it first (lz4 -d), or pass a reader"),
        ));
    }
    Ok(if name.ends_with(".gz") {
        let r = limited(f, limit, |f| {
            Ok::<_, NodeError>(flate2::read::MultiGzDecoder::new(f))
        })?;
        Box::new(BufReader::with_capacity(1 << 20, r))
    } else if name.ends_with(".zst") {
        let z = limited(f, limit, |f| {
            ZstFrames::new(BufReader::new(f), name.as_ref())
        })?;
        Box::new(BufReader::with_capacity(1 << 20, z))
    } else {
        Box::new(BufReader::with_capacity(1 << 20, f))
    })
}

/// The largest window `zstd -d` accepts without `--long` or `--memory`:
/// 2^27 bytes (its message: "Window size larger than maximum : 134217729
/// > 134217728").
const ZSTD_MAX_WINDOW: u64 = 1 << 27;

/// A `.zst` file as one stream of bytes: every frame in order, skippable
/// frames skipped, each frame's content size and checksum compared.
/// ruzstd's `StreamingDecoder` stops after the first frame and never
/// compares the checksum, so this drives its `FrameDecoder` directly.
struct ZstFrames<R: BufRead> {
    src: R,
    dec: ruzstd::decoding::FrameDecoder,
    /// The file, for messages.
    name: String,
    /// Frames begun so far, skippable ones included: the current frame's
    /// number, counted from 1.
    frame: u64,
    /// Inside a data frame whose bytes are not all returned yet.
    in_frame: bool,
    /// The current frame's `Frame_Content_Size`, if its header has one.
    declared: Option<u64>,
    /// Bytes of the current frame returned so far.
    produced: u64,
    /// The first decoding error, returned again on every later read.
    failed: Option<String>,
}

/// What a zstd frame's header says, read as RFC 8878 (section 3.1) lays it
/// out: ruzstd does not give out the reserved bit, or whether a content size
/// was declared.
enum ZstHeader {
    Data(ZstFrame),
    /// A skippable frame and the length of its content.
    Skip(u32),
}

struct ZstFrame {
    /// The descriptor's reserved bit, which must be 0.
    reserved: bool,
    /// `Window_Size` in bytes: the content size in a single-segment frame.
    window: u64,
    /// `Frame_Content_Size`, if the header has one.
    content_size: Option<u64>,
}

impl ZstHeader {
    fn read(r: &mut impl Read) -> std::io::Result<Self> {
        let mut u = |n: usize| -> std::io::Result<u64> {
            let mut b = [0; 8];
            r.read_exact(&mut b[..n])?;
            Ok(u64::from_le_bytes(b))
        };
        let magic = u(4)?;
        if (0x184D_2A50..=0x184D_2A5F).contains(&magic) {
            let length = u(4)?;
            return Ok(Self::Skip(u32::try_from(length).expect("4 bytes")));
        }
        if magic != 0xFD2F_B528 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("wrong magic number 0x{magic:08X}"),
            ));
        }
        let descriptor = u(1)?;
        let single_segment = descriptor & 0x20 != 0;
        let window = if single_segment {
            None
        } else {
            let w = u(1)?;
            let base = 1 << (10 + (w >> 3));
            Some(base + base / 8 * (w & 7))
        };
        // The dictionary id: ruzstd refuses a frame that needs one.
        u([0, 1, 2, 4][(descriptor & 3) as usize])?;
        let content_size = match descriptor >> 6 {
            0 if single_segment => Some(u(1)?),
            0 => None,
            1 => Some(u(2)? + 256),
            2 => Some(u(4)?),
            _ => Some(u(8)?),
        };
        Ok(Self::Data(ZstFrame {
            reserved: descriptor & 8 != 0,
            window: window.or(content_size).expect("one of them is there"),
            content_size,
        }))
    }
}

/// Reads through to `src`, keeping a copy of every byte read.
struct Recorder<'a, R> {
    src: &'a mut R,
    seen: Vec<u8>,
}

impl<R: Read> Read for Recorder<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.src.read(buf)?;
        self.seen.extend_from_slice(&buf[..n]);
        Ok(n)
    }
}

impl<R: BufRead> ZstFrames<R> {
    /// Read the first frame header now, so a file that is not zstd fails
    /// to open, with the same `InvalidData` error a later frame gives.
    fn new(src: R, name: &str) -> std::io::Result<Self> {
        let mut z = Self {
            src,
            dec: ruzstd::decoding::FrameDecoder::new(),
            name: name.to_owned(),
            frame: 0,
            in_frame: false,
            declared: None,
            produced: 0,
            failed: None,
        };
        z.next_frame()?;
        Ok(z)
    }

    /// Record a decoding error, which every later read returns again.
    fn fail(&mut self, msg: impl fmt::Display) -> std::io::Error {
        let msg = format!("{}: zstd frame {}: {msg}", self.name, self.frame);
        self.failed = Some(msg.clone());
        std::io::Error::new(std::io::ErrorKind::InvalidData, msg)
    }

    /// At a frame boundary: start the next data frame, skipping skippable
    /// frames. `Ok(false)` at a clean end of the file.
    fn next_frame(&mut self) -> std::io::Result<bool> {
        loop {
            if self.src.fill_buf()?.is_empty() {
                if self.frame == 0 {
                    // `zstd -t`: "unexpected end of file".
                    self.frame = 1;
                    return Err(self.fail("empty file, no zstd frame"));
                }
                // A file cut exactly between two frames ends here too:
                // nothing in the format tells it from a complete file.
                return Ok(false);
            }
            self.frame += 1;
            // Read the header ourselves, to check it as `zstd -d` does,
            // then hand the same bytes to the decoder.
            let mut rec = Recorder {
                src: &mut self.src,
                seen: Vec::with_capacity(18),
            };
            let header = ZstHeader::read(&mut rec);
            let seen = rec.seen;
            let frame = match header {
                Ok(ZstHeader::Data(frame)) => frame,
                Ok(ZstHeader::Skip(length)) => {
                    let want = u64::from(length);
                    let got = std::io::copy(&mut (&mut self.src).take(want), &mut std::io::sink())?;
                    if got != want {
                        return Err(
                            self.fail(format!("skippable frame cut short: {got} of {want} bytes"))
                        );
                    }
                    continue;
                }
                Err(e) if self.frame == 1 => {
                    return Err(self.fail(format!("not a zstd frame: {e}")));
                }
                Err(e) => {
                    let after = self.frame - 1;
                    return Err(self.fail(format!(
                        "not a zstd frame after frame {after} (cut short, or trailing bytes): {e}"
                    )));
                }
            };
            if frame.reserved {
                // `zstd -t`: "Unsupported frame parameter".
                return Err(self.fail("bad frame header: reserved bit set"));
            }
            let window = frame.window;
            // R3(a): one limit for every frame, zstd's. ruzstd's own is
            // 100 MiB.
            if window > ZSTD_MAX_WINDOW {
                return Err(self.fail(format!(
                    "window of {window} bytes is over zstd's limit of {ZSTD_MAX_WINDOW} \
                     (128 MiB; `zstd -d` needs --long for it too)"
                )));
            }
            self.declared = frame.content_size;
            self.produced = 0;
            self.dec.set_max_window_size(ZSTD_MAX_WINDOW);
            if let Err(e) = self.dec.reset(&mut &seen[..]) {
                return Err(self.fail(e));
            }
            self.in_frame = true;
            return Ok(true);
        }
    }

    /// The current frame's bytes are all returned: compare its declared
    /// content size and its checksum.
    fn end_frame(&mut self) -> std::io::Result<()> {
        self.in_frame = false;
        // R3(b): `zstd -t` says "Data corruption detected".
        if let Some(d) = self.declared.filter(|&d| d != self.produced) {
            let got = self.produced;
            return Err(self.fail(format!(
                "frame decoded to {got} bytes, its header declares a content size of {d}: \
                 the file is damaged"
            )));
        }
        if let Some(stored) = self.dec.get_checksum_from_data() {
            let computed = self
                .dec
                .get_calculated_checksum()
                .expect("ruzstd is built with the hash feature");
            if stored != computed {
                return Err(self.fail(format!(
                    "content checksum mismatch (stored {stored:08x}, computed {computed:08x}): \
                     the file is damaged"
                )));
            }
        }
        Ok(())
    }
}

impl<R: BufRead> Read for ZstFrames<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use ruzstd::decoding::BlockDecodingStrategy;
        if let Some(msg) = &self.failed {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                msg.clone(),
            ));
        }
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if !self.in_frame {
                if !self.next_frame()? {
                    return Ok(0);
                }
                continue;
            }
            let n = match self.dec.read(buf) {
                Ok(n) => n,
                Err(e) => return Err(self.fail(e)),
            };
            self.produced += n as u64;
            // More bytes than declared: fail before returning them.
            if let Some(d) = self.declared.filter(|&d| self.produced > d) {
                return Err(self.fail(format!(
                    "frame decodes to more bytes than its header's content size of {d}: \
                     the file is damaged"
                )));
            }
            // Compare the checksum with the frame's last bytes, so a
            // reader that stops right at the end of a frame still has it
            // checked.
            if self.dec.is_finished() && self.dec.can_collect() == 0 {
                self.end_frame()?;
            }
            if n > 0 {
                return Ok(n);
            }
            if self.in_frame {
                if let Err(e) = self
                    .dec
                    .decode_blocks(&mut self.src, BlockDecodingStrategy::UptoBytes(buf.len()))
                {
                    return Err(self.fail(e));
                }
            }
        }
    }
}

/// Open several node files as one stream, in the order given, each as
/// [`open`] would. For the hourly files a node, or an archive of node
/// output, writes: pass the hours in order. Separate adjacent JSON lines
/// even when the earlier hour lacks its final newline.
///
/// # Errors
///
/// As [`open`], for the first file that fails.
pub fn open_many<P: AsRef<Path>>(paths: &[P]) -> Result<Box<dyn BufRead>, NodeError> {
    let mut parts = Vec::with_capacity(paths.len());
    for p in paths {
        parts.push(open(p)?);
    }
    parts.reverse();
    let joined = Concat {
        parts,
        unterminated: false,
    };
    Ok(Box::new(BufReader::with_capacity(1 << 20, joined)))
}

/// Readers read one after another (last element first).
struct Concat {
    parts: Vec<Box<dyn BufRead>>,
    unterminated: bool,
}

impl std::io::Read for Concat {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        while let Some(r) = self.parts.last_mut() {
            let n = r.read(buf)?;
            if n > 0 {
                self.unterminated = buf[n - 1] != b'\n';
                return Ok(n);
            }
            self.parts.pop();
            if self.unterminated && !self.parts.is_empty() {
                self.unterminated = false;
                buf[0] = b'\n';
                return Ok(1);
            }
        }
        Ok(0)
    }
}

/// Time in force of a resting order, where the data says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tif {
    /// Post-only.
    Alo,
    /// Good till canceled.
    Gtc,
    /// Immediate or cancel.
    Ioc,
}

impl Tif {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "Alo" => Some(Self::Alo),
            "Gtc" => Some(Self::Gtc),
            "Ioc" => Some(Self::Ioc),
            _ => None,
        }
    }
}

/// One resting order in a checkpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckpointOrder {
    /// Order id.
    pub oid: u64,
    /// Side.
    pub side: Side,
    /// Limit price.
    pub px: Px,
    /// Resting size.
    pub sz: Sz,
    /// Time in force, if the checkpoint gives it.
    pub tif: Option<Tif>,
    /// Placement time in ms, if the checkpoint gives it.
    pub ts_ms: Option<u64>,
}

/// One coin's book at the end of a block, from the node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    /// The block this is the book after.
    pub height: u64,
    /// Bids, best price first, each level in queue order.
    pub bids: Vec<CheckpointOrder>,
    /// Asks, best price first, each level in queue order.
    pub asks: Vec<CheckpointOrder>,
}

impl Checkpoint {
    /// Resting orders.
    #[must_use]
    pub fn len(&self) -> usize {
        self.bids.len() + self.asks.len()
    }

    /// True if no order rests.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The checkpoint as a [`Snapshot`], to compare with [`Book::snapshot`].
    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        fn levels(orders: &[CheckpointOrder]) -> Vec<(Px, Vec<(u64, Sz)>)> {
            let mut out: Vec<(Px, Vec<(u64, Sz)>)> = Vec::new();
            for o in orders {
                match out.last_mut() {
                    Some((px, v)) if *px == o.px => v.push((o.oid, o.sz)),
                    _ => out.push((o.px, vec![(o.oid, o.sz)])),
                }
            }
            out
        }
        Snapshot {
            bids: levels(&self.bids),
            asks: levels(&self.asks),
        }
    }

    /// Compare queues directly in the common case. Keep the full snapshot
    /// diagnostic for the first differing level on a mismatch.
    pub(crate) fn difference(&self, book: &Book) -> Option<String> {
        for (side, expected) in [(Side::Bid, &self.bids), (Side::Ask, &self.asks)] {
            let actual = book.levels_best_first(side).flat_map(|(px, _)| {
                book.iter_level_orders(side, px)
                    .map(move |(oid, sz)| (px, oid, sz))
            });
            if !actual.eq(expected.iter().map(|o| (o.px, o.oid, o.sz))) {
                return book.snapshot().diff(&self.snapshot());
            }
        }
        None
    }

    /// A book holding these orders, with room for `orders` live orders and
    /// `levels` levels per side.
    ///
    /// # Errors
    ///
    /// Returns a description if an oid repeats or a side is not sorted
    /// best price first.
    pub fn book(&self, orders: usize, levels: usize) -> Result<Book, String> {
        let mut book = Book::with_capacity(orders.max(self.len()), levels);
        for (side, list) in [(Side::Bid, &self.bids), (Side::Ask, &self.asks)] {
            for w in list.windows(2) {
                let ok = match side {
                    Side::Bid => w[0].px >= w[1].px,
                    Side::Ask => w[0].px <= w[1].px,
                };
                if !ok {
                    return Err(format!(
                        "checkpoint {}: {side:?} side not sorted best first at oid {}",
                        self.height, w[1].oid
                    ));
                }
            }
            // SortedLevels stores the best level last. Append levels from
            // worst to best instead of moving the whole vector on each new
            // price. Only reverse the groups, never FIFO within a price.
            for level in list.chunk_by(|a, b| a.px == b.px).rev() {
                for o in level {
                    book.add(o.oid, side, o.px, o.sz, None)
                        .map_err(|e| format!("checkpoint {}: {e}", self.height))?;
                }
            }
        }
        Ok(book)
    }
}

#[derive(Deserialize)]
struct CkOrder<'a> {
    #[serde(default, borrow)]
    coin: Option<&'a str>,
    #[serde(borrow)]
    side: &'a str,
    #[serde(rename = "limitPx", borrow)]
    limit_px: &'a str,
    #[serde(borrow)]
    sz: &'a str,
    oid: u64,
    #[serde(default)]
    timestamp: Option<u64>,
    #[serde(rename = "isTrigger", default)]
    is_trigger: bool,
    #[serde(default, borrow)]
    tif: Option<&'a str>,
}

/// An info-server order: `[user, order]`, or the bare order.
#[derive(Deserialize)]
#[serde(untagged)]
enum InfoOrder<'a> {
    WithUser(IgnoredAny, #[serde(borrow)] CkOrder<'a>),
    Bare(#[serde(borrow)] CkOrder<'a>),
}

#[derive(Deserialize)]
struct InfoBook<'a> {
    #[serde(borrow)]
    book_orders: (Vec<InfoOrder<'a>>, Vec<InfoOrder<'a>>),
}

#[derive(Deserialize)]
struct InfoSnapshot<'a> {
    height: u64,
    #[serde(borrow)]
    books: Vec<(&'a str, &'a RawValue)>,
}

fn parse_side(s: &str) -> Option<Side> {
    match s {
        "B" | "Bid" => Some(Side::Bid),
        "A" | "Ask" => Some(Side::Ask),
        _ => None,
    }
}

fn ck_order(o: &CkOrder, scale: Scale) -> Result<Option<CheckpointOrder>, String> {
    if o.is_trigger {
        // Untriggered stop and take-profit orders do not rest on the book.
        return Ok(None);
    }
    let side = parse_side(o.side).ok_or_else(|| format!("oid {}: side {:?}", o.oid, o.side))?;
    let px = scale
        .parse_px(o.limit_px)
        .map_err(|e| format!("oid {}: {e}", o.oid))?;
    let sz = scale
        .parse_sz(o.sz)
        .map_err(|e| format!("oid {}: {e}", o.oid))?;
    Ok(Some(CheckpointOrder {
        oid: o.oid,
        side,
        px,
        sz,
        tif: o.tif.and_then(Tif::parse),
        ts_ms: o.timestamp,
    }))
}

/// The height a checkpoint file states, if it does, and its raw books by
/// coin. The three formats are described at [`read_checkpoint`].
pub(crate) fn checkpoint_books(text: &str) -> serde_json::Result<RawBooks<'_>> {
    let body = text.trim_start();
    // `includeHeightInOutput` makes the info server write `[height, books]`.
    let height_first = body
        .strip_prefix('[')
        .and_then(|t| t.trim_start().bytes().next())
        .is_some_and(|c| c.is_ascii_digit());
    let (height, books): RawBooks<'_> = if body.starts_with('{') {
        let snap: InfoSnapshot = serde_json::from_str(text)?;
        (Some(snap.height), snap.books)
    } else if height_first {
        let (h, books) = serde_json::from_str(text)?;
        (Some(h), books)
    } else {
        (None, serde_json::from_str(text)?)
    };
    // Replay, extraction and inventory must agree on a unique book per market.
    let mut seen = FxHashSet::default();
    for &(coin, _) in &books {
        if !seen.insert(coin) {
            return Err(serde::de::Error::custom(format!(
                "duplicate checkpoint book for {coin}"
            )));
        }
    }
    Ok((height, books))
}

pub(crate) type RawBooks<'a> = (Option<u64>, Vec<(&'a str, &'a RawValue)>);

/// The bids and asks of one book: `[bids, asks]` (`compute-l4-snapshots`,
/// and the info server as nodes write it) or `{"book_orders": [bids, asks],
/// ..}`. An order is bare or `[user, order]` (with users).
fn book_sides(raw: &RawValue) -> serde_json::Result<BookSides<'_>> {
    if raw.get().trim_start().starts_with('{') {
        serde_json::from_str::<InfoBook>(raw.get()).map(|b| b.book_orders)
    } else {
        serde_json::from_str(raw.get())
    }
}

type BookSides<'a> = (Vec<InfoOrder<'a>>, Vec<InfoOrder<'a>>);

/// Orders resting in one raw book of [`checkpoint_books`]. Untriggered
/// stop and take-profit orders do not rest and are not counted.
pub(crate) fn resting_in(raw: &RawValue) -> serde_json::Result<u64> {
    let (bids, asks) = book_sides(raw)?;
    let resting = bids.iter().chain(&asks).filter(|o| {
        let (InfoOrder::WithUser(_, o) | InfoOrder::Bare(o)) = o;
        !o.is_trigger
    });
    Ok(resting.count() as u64)
}

/// Orders resting in every book of a checkpoint file, by coin, counted as
/// [`resting_in`] counts them.
///
/// # Errors
///
/// As [`read_checkpoint`], and if the file states a height that is not
/// `height`.
pub(crate) fn count_resting(path: &Path, height: u64) -> Result<Vec<(String, u64)>, NodeError> {
    const F: &str = "checkpoint";
    let mut text = String::new();
    open(path)?.read_to_string(&mut text)?;
    let (stated, books) = checkpoint_books(&text).map_err(|e| rec(F, 0, e))?;
    if let Some(h) = stated.filter(|&h| h != height) {
        return Err(rec(F, 0, format!("named for height {height}, says {h}")));
    }
    books
        .into_iter()
        .map(|(coin, raw)| {
            let n = resting_in(raw).map_err(|e| rec(F, 0, format!("{coin}: {e}")))?;
            Ok((coin.to_owned(), n))
        })
        .collect()
}

/// Read one coin's checkpoint.
///
/// `height` is required for `compute-l4-snapshots` output, which does not
/// say its block (the node names the file by it); an info-server snapshot
/// carries its own, and a `height` given for one must agree.
///
/// # Errors
///
/// Returns [`NodeError`] if the input is not one of the two formats, the
/// coin is missing, or a value does not parse at `scale`.
pub fn read_checkpoint(
    mut reader: impl Read,
    coin: &str,
    scale: Scale,
    height: Option<u64>,
) -> Result<Checkpoint, NodeError> {
    let mut text = String::new();
    reader.read_to_string(&mut text)?;
    CheckpointView::parse(&text, height)?.market(coin, scale)
}

/// A live seed must come from a single publication. Read and index the
/// snapshot once, even if another file takes its name during decoding.
pub(crate) fn read_checkpoint_markets<'a>(
    path: &Path,
    markets: impl Iterator<Item = (&'a str, Scale)>,
    height: Option<u64>,
) -> Result<Vec<Checkpoint>, NodeError> {
    let mut text = String::new();
    open(path)?.read_to_string(&mut text)?;
    let view = CheckpointView::parse(&text, height)?;
    markets
        .map(|(coin, scale)| view.market(coin, scale))
        .collect()
}

struct CheckpointView<'a> {
    height: u64,
    books: Vec<(&'a str, &'a RawValue)>,
}

impl<'a> CheckpointView<'a> {
    fn parse(text: &'a str, height: Option<u64>) -> Result<Self, NodeError> {
        const F: &str = "checkpoint";
        let (file_h, books) = checkpoint_books(text).map_err(|e| rec(F, 0, e))?;
        let h = match (file_h, height) {
            (Some(f), Some(g)) if f != g => {
                return Err(rec(F, 0, format!("height {g} given, file says {f}")));
            }
            (Some(f), _) => f,
            (None, Some(g)) => g,
            (None, None) => {
                return Err(rec(
                    F,
                    0,
                    "a compute-l4-snapshots file needs its height (the block it is the book after)",
                ));
            }
        };
        Ok(Self { height: h, books })
    }

    fn market(&self, coin: &str, scale: Scale) -> Result<Checkpoint, NodeError> {
        const F: &str = "checkpoint";
        let books = &self.books;
        let raw = books
            .iter()
            .find(|(c, _)| *c == coin)
            .ok_or_else(|| rec(F, 0, no_book(coin, books.iter().map(|(c, _)| *c))))?
            .1;
        let (b, a) = book_sides(raw).map_err(|e| rec(F, 0, e))?;
        let unwrap = |v: &[InfoOrder<'_>]| -> Result<Vec<CheckpointOrder>, String> {
            let mut out = Vec::with_capacity(v.len());
            for o in v {
                let (InfoOrder::WithUser(_, o) | InfoOrder::Bare(o)) = o;
                if let Some(c) = ck_order(o, scale)? {
                    if let Some(other) = o.coin.filter(|&name| name != coin) {
                        return Err(format!("oid {} belongs to {other}, expected {coin}", o.oid));
                    }
                    out.push(c);
                }
            }
            Ok(out)
        };
        let bids = unwrap(&b).map_err(|e| rec(F, 0, sz_hint(coin, e)))?;
        let asks = unwrap(&a).map_err(|e| rec(F, 0, sz_hint(coin, e)))?;
        for (want, list) in [(Side::Bid, &bids), (Side::Ask, &asks)] {
            if let Some(o) = list.iter().find(|o| o.side != want) {
                return Err(rec(F, 0, format!("oid {} listed on the wrong side", o.oid)));
            }
        }
        Ok(Checkpoint {
            height: self.height,
            bids,
            asks,
        })
    }
}

/// Read a checkpoint file (see [`read_checkpoint`] and [`open`]).
///
/// # Errors
///
/// As [`read_checkpoint`].
pub fn read_checkpoint_file(
    path: impl AsRef<Path>,
    coin: &str,
    scale: Scale,
    height: Option<u64>,
) -> Result<Checkpoint, NodeError> {
    read_checkpoint(open(path)?, coin, scale, height)
}

/// Nanoseconds since the Unix epoch of a node time such as
/// `2026-12-16T19:16:30.966113088` (UTC, up to 9 fraction digits).
/// A trailing `Z` is allowed only after fractional seconds.
///
/// # Errors
///
/// Rejects malformed times, invalid calendar dates, leap seconds and
/// timestamps outside the unsigned 64-bit nanosecond range.
pub fn parse_time_ns(text: &str) -> Result<u64, String> {
    let civil = if text.as_bytes().get(19) == Some(&b'.') {
        text.strip_suffix('Z').unwrap_or(text)
    } else {
        text
    };
    crate::oxford::trade::parse_time_ns(civil).ok_or_else(|| format!("bad time {text:?}"))
}

#[derive(Deserialize)]
struct Line<'a, T> {
    #[serde(borrow)]
    block_time: &'a str,
    block_number: u64,
    events: smallvec::SmallVec<[T; 8]>,
}

#[derive(Deserialize)]
struct DiffEv<'a, B = Payload<'a>> {
    oid: u64,
    #[serde(borrow, default)]
    user: Option<Cow<'a, str>>,
    #[serde(borrow)]
    coin: &'a str,
    #[serde(borrow)]
    side: &'a str,
    #[serde(borrow)]
    px: &'a str,
    raw_book_diff: B,
}

#[derive(Clone, Copy, Deserialize)]
struct NewBody<'a> {
    #[serde(borrow)]
    sz: &'a str,
    #[serde(rename = "insertBefore", default)]
    insert_before: Option<u64>,
}

#[derive(Clone, Copy, Deserialize)]
struct UpdateBody<'a> {
    #[serde(rename = "origSz", borrow)]
    orig_sz: &'a str,
    #[serde(rename = "newSz", borrow)]
    new_sz: &'a str,
}

#[derive(Clone, Copy, Deserialize)]
enum DiffBody<'a> {
    #[serde(rename = "new", borrow)]
    New(NewBody<'a>),
    #[serde(rename = "update", borrow)]
    Update(UpdateBody<'a>),
}

#[derive(Deserialize)]
struct FillEv<'a> {
    #[serde(borrow)]
    coin: &'a str,
    // Older extracts may omit these. Check them when joining maker updates.
    #[serde(default, borrow)]
    px: Option<&'a str>,
    #[serde(default, borrow)]
    side: Option<&'a str>,
    #[serde(borrow)]
    sz: &'a str,
    oid: u64,
    crossed: bool,
    #[serde(default, borrow)]
    dir: Option<&'a RawValue>,
    tid: u64,
    #[serde(rename = "twapId", default)]
    twap_id: Option<IgnoredAny>,
    #[serde(rename = "priorityGas", default, borrow)]
    priority_gas: Option<&'a RawValue>,
}

// Parse new/update bodies directly with their parent. The fallback keeps
// the old policy for unsupported bodies on markets we do not subscribe to.
#[derive(Clone, Copy)]
enum Payload<'a> {
    Remove,
    Parsed(DiffBody<'a>),
    Raw(&'a RawValue),
}

impl<'a> Payload<'a> {
    fn body(self) -> serde_json::Result<Option<DiffBody<'a>>> {
        match self {
            Self::Remove => Ok(None),
            Self::Parsed(body) => Ok(Some(body)),
            Self::Raw(r) if r.get() == r#""remove""# => Ok(None),
            Self::Raw(r) => serde_json::from_str(r.get()).map(Some),
        }
    }
}

impl<'de> Deserialize<'de> for Payload<'de> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Payload<'de>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("remove or a book diff object")
            }
            fn visit_borrowed_str<E: serde::de::Error>(
                self,
                v: &'de str,
            ) -> Result<Self::Value, E> {
                if v == "remove" {
                    Ok(Payload::Remove)
                } else {
                    Err(E::custom("unknown book diff"))
                }
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<Self::Value, M::Error> {
                use serde::de::Error;
                let body = match map.next_key::<&str>()? {
                    Some("new") => DiffBody::New(map.next_value()?),
                    Some("update") => DiffBody::Update(map.next_value()?),
                    _ => return Err(M::Error::custom("unknown book diff")),
                };
                if map.next_key::<IgnoredAny>()?.is_some() {
                    return Err(M::Error::custom("multiple book diffs"));
                }
                Ok(Payload::Parsed(body))
            }
        }
        d.deserialize_any(Visitor)
    }
}

// The node emits a stable compact field order. Accept only that exact JSON
// subset here. Reordered keys, escapes, unknown bodies and malformed input
// all go through the compatibility decoder, including its error reporting.
fn compact_diffs(mut s: &str) -> Option<Line<'_, DiffEv<'_>>> {
    fn eat(s: &mut &str, prefix: &str) -> Option<()> {
        *s = s.strip_prefix(prefix)?;
        Some(())
    }
    fn string<'a>(s: &mut &'a str) -> Option<&'a str> {
        eat(s, "\"")?;
        let (v, rest) = s.split_once('"')?;
        if v.bytes().any(|b| b < 32 || b == b'\\') {
            return None;
        }
        *s = rest;
        Some(v)
    }
    fn uint(s: &mut &str) -> Option<u64> {
        let n = s
            .as_bytes()
            .iter()
            .take_while(|x| x.is_ascii_digit())
            .count();
        if n == 0 || (n > 1 && s.starts_with('0')) {
            return None;
        }
        let value = s[..n].parse().ok()?;
        *s = &s[n..];
        Some(value)
    }
    eat(&mut s, r#"{"local_time":"#)?;
    string(&mut s)?;
    eat(&mut s, r#","block_time":"#)?;
    let block_time = string(&mut s)?;
    eat(&mut s, r#","block_number":"#)?;
    let block_number = uint(&mut s)?;
    eat(&mut s, r#","events":["#)?;
    let mut events = smallvec::SmallVec::new();
    while s != "]}" {
        if !events.is_empty() {
            eat(&mut s, ",")?;
        }
        eat(&mut s, r#"{"user":"#)?;
        let user = Some(Cow::Borrowed(string(&mut s)?));
        eat(&mut s, r#","oid":"#)?;
        let oid = uint(&mut s)?;
        eat(&mut s, r#","coin":"#)?;
        let coin = string(&mut s)?;
        eat(&mut s, r#","side":"#)?;
        let side = string(&mut s)?;
        eat(&mut s, r#","px":"#)?;
        let px = string(&mut s)?;
        eat(&mut s, r#","raw_book_diff":"#)?;
        let raw_book_diff = if eat(&mut s, r#""remove""#).is_some() {
            Payload::Remove
        } else if eat(&mut s, r#"{"new":{"sz":"#).is_some() {
            let sz = string(&mut s)?;
            let insert_before = if eat(&mut s, r#","insertBefore":"#).is_some() {
                Some(uint(&mut s)?)
            } else {
                None
            };
            eat(&mut s, "}}")?;
            Payload::Parsed(DiffBody::New(NewBody { sz, insert_before }))
        } else {
            eat(&mut s, r#"{"update":{"origSz":"#)?;
            let orig_sz = string(&mut s)?;
            eat(&mut s, r#","newSz":"#)?;
            let new_sz = string(&mut s)?;
            eat(&mut s, "}}")?;
            Payload::Parsed(DiffBody::Update(UpdateBody { orig_sz, new_sz }))
        };
        eat(&mut s, "}")?;
        events.push(DiffEv {
            oid,
            user,
            coin,
            side,
            px,
            raw_book_diff,
        });
    }
    Some(Line {
        block_time,
        block_number,
        events,
    })
}

fn live_diffs(s: &str) -> serde_json::Result<Line<'_, DiffEv<'_>>> {
    if let Some(fast) = compact_diffs(s) {
        return Ok(fast);
    }
    if let Ok(fast) = serde_json::from_str(s) {
        return Ok(fast);
    }
    let l: Line<DiffEv<&RawValue>> = serde_json::from_str(s)?;
    Ok(Line {
        block_number: l.block_number,
        block_time: l.block_time,
        events: l
            .events
            .into_iter()
            .map(|e| DiffEv {
                oid: e.oid,
                user: e.user,
                coin: e.coin,
                side: e.side,
                px: e.px,
                raw_book_diff: Payload::Raw(e.raw_book_diff),
            })
            .collect(),
    })
}

/// Whether a fill's `dir` is one no order book trade has: the position
/// changed hands with no resting order, so the diffs say nothing of it. Seen
/// on mainnet: a liquidation taken over by the backstop ("Liquidated Isolated
/// Long") and "Net Child Vaults". The list is of what book trades say, so a
/// kind of transfer not seen yet counts as one. A fill with no `dir` does not.
#[doc(hidden)]
#[must_use]
pub fn off_book(dir: Option<&RawValue>) -> bool {
    dir.is_some_and(|d| !is_book_dir(d.get().trim_matches('"')))
}

/// Whether `dir` is a transfer known never to touch the book. A label that
/// is neither this nor a book trade's is judged by the diffs: if one shows
/// the order trading, it traded.
pub(crate) fn known_transfer(dir: Option<&RawValue>) -> bool {
    dir.is_some_and(|d| {
        let d = d.get().trim_matches('"');
        d.starts_with("Liquidated ") || matches!(d, "Auto-Deleveraging" | "Net Child Vaults")
    })
}

/// Whether `dir` is one an order book trade has (see [`off_book`]).
pub(crate) fn is_book_dir(dir: &str) -> bool {
    matches!(
        dir,
        "Open Long"
            | "Open Short"
            | "Close Long"
            | "Close Short"
            | "Long > Short"
            | "Short > Long"
            | "Buy"
            | "Sell"
    )
}

/// A fill's `priorityGas` (number or string) if it is above zero.
fn gas_paid(gas: Option<&RawValue>) -> Option<f64> {
    gas.and_then(|g| g.get().trim_matches('"').parse::<f64>().ok())
        .filter(|&v| v > 0.0 && v.is_finite())
}

/// A historical taker order that paid a priority fee on its fills
/// (`priorityGas` in node fills), one per order and block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaidTaker {
    /// Block time, ns.
    pub ts_ns: u64,
    /// The taker's order id.
    pub oid: u64,
    /// [`Event::seq`] of the last event the order caused: its last fill,
    /// the remove of an order it emptied, or a side effect right after.
    pub last_seq: u64,
    /// The fee on its fills of this coin, in HYPE. The node rounds each
    /// fill's fee up to 10^-8 HYPE.
    pub gas: f64,
    /// Price times size of those fills, in the quote currency.
    pub notional: f64,
}

impl PaidTaker {
    /// The rate it paid, in units of 10^-8 of filled notional, at a HYPE
    /// price of `hype_px` (Hyperliquid converts at the spot mark price of
    /// the moment, which the fills do not carry). `None` if the figures
    /// give no rate. The node's rounding makes this an upper bound, by up
    /// to 10^-8 HYPE a fill.
    #[must_use]
    pub fn rate(&self, hype_px: f64) -> Option<u64> {
        let r = self.gas * hype_px / self.notional * 1e8;
        // At most 100%, which Hyperliquid caps the rate at.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        (r.is_finite() && r > 0.0).then(|| r.ceil().min(1e8) as u64)
    }
}

#[derive(Deserialize)]
struct StatusEv<'a> {
    #[serde(borrow)]
    status: &'a str,
    #[serde(borrow)]
    order: StatusOrder<'a>,
}

#[derive(Deserialize)]
struct StatusOrder<'a> {
    #[serde(default, borrow)]
    cloid: Option<&'a RawValue>,
    #[serde(borrow)]
    coin: &'a str,
    oid: u64,
    #[serde(default, borrow)]
    tif: Option<&'a str>,
    #[serde(default, rename = "reduceOnly")]
    reduce_only: bool,
}

/// Counts from reading node files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeReport {
    /// Block lines read from the diffs.
    pub blocks: usize,
    /// Blocks with at least one event for the coin.
    pub blocks_with_events: usize,
    /// Events kept.
    pub events: usize,
    /// Adds placed with `insertBefore`.
    pub insert_before: usize,
    /// `update` diffs matched to a maker fill: trades.
    pub fills: usize,
    /// `update` diffs with no maker fill: size cuts.
    pub resizes: usize,
    /// The size cuts of [`Self::resizes`] on orders the statuses mark
    /// reduce-only: Hyperliquid shrinks those as the position closes, so
    /// they are expected and do not count toward [`MAX_RESIZE_SHARE`].
    pub resizes_reduce_only: usize,
    /// Maker fills with no `update` diff in their block.
    pub fills_unmatched: usize,
    /// Fills that never touched the book, left out of
    /// [`Self::fills_unmatched`]: a known transfer (a backstop liquidation, a
    /// netting between vaults), or a `dir` no book trade has and no `update` diff.
    pub fills_off_book: usize,
    /// Adds whose time in force no data gave, taken as post-only (ALO):
    /// most resting orders are, and a post-only add never trades with a
    /// hypothetical order (Hyperliquid would reject it), so the guess
    /// never invents a fill.
    pub adds_tif_guessed: usize,
    /// Taker fills that paid a priority fee (`priorityGas` above zero).
    pub priority_fills: usize,
    /// Removes no status explained.
    pub removes_unexplained: usize,
    /// Removes taken as the first half of a modify: the same user adds on
    /// the same side right after, so the remove takes that add's class.
    pub modify_halves: usize,
    /// Checkpoints compared after seeding.
    pub checkpoints_checked: usize,
    /// Height of the last checkpoint compared: the replay ends there
    /// ([`verified_replay`]). Zero before verification.
    pub verified_to: u64,
    /// Blocks with events read after the last checkpoint compared and left
    /// out of the replay, since nothing checked them.
    pub blocks_unchecked: usize,
    /// Orders in the seeding checkpoint.
    pub seeds: usize,
    /// Checkpoints left out of a load with no end given because the files
    /// end before them ([`crate::source::NodeFiles`]); empty otherwise.
    pub checkpoints_beyond_data: Vec<u64>,
}

/// Node files for one coin, read into events.
#[derive(Debug)]
pub struct NodeData {
    /// Coin.
    pub coin: String,
    /// Scale the prices and sizes were read at.
    pub scale: Scale,
    /// First and last block read.
    pub blocks: Option<(u64, u64)>,
    /// Events in execution order.
    pub events: Vec<Event>,
    /// Block times (ns) of the blocks where a taker of this coin paid a
    /// priority fee: a hypothetical taker, which pays none, goes after
    /// those blocks' historical takers ([`crate::sim::Simulator::with_paid_takers`]).
    pub paid_taker_blocks: Vec<u64>,
    /// The taker orders that paid, with their place among the events, in
    /// stream order ([`ranked_takers`]). An order none of whose fills
    /// matched an event is left out; its block is still in
    /// [`Self::paid_taker_blocks`].
    pub paid_takers: Vec<PaidTaker>,
    /// Counts.
    pub report: NodeReport,
}

/// The paid takers with the rate of each, for
/// [`crate::sim::Simulator::with_taker_priority`]: from `rates` by oid
/// ([`crate::priority::AloRates::ioc`], exact) where it has the order, else
/// from the fee and `hype_px`, else unknown.
#[must_use]
#[allow(clippy::implicit_hasher)] // the type `AloRates` holds
pub fn ranked_takers(
    paid: &[PaidTaker],
    rates: Option<&FxHashMap<u64, u64>>,
    hype_px: Option<f64>,
) -> Vec<crate::sim::RankedTaker> {
    paid.iter()
        .map(|t| crate::sim::RankedTaker {
            ts_ns: t.ts_ns,
            last_seq: t.last_seq,
            rate: rates
                .and_then(|r| r.get(&t.oid).copied())
                .or_else(|| hype_px.and_then(|p| t.rate(p))),
        })
        .collect()
}

/// Reads node files for one coin.
///
/// ```no_run
/// use hyperghost::node::{NodeReader, open};
/// use hyperghost::Scale;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let data = NodeReader::new("SOL", Scale::perp(2))
///     .read(open("node_raw_book_diffs/hourly/20261216/19")?,
///           open("node_fills_by_block/hourly/20261216/19")?)?;
/// # Ok(()) }
/// ```
#[derive(Debug, Clone)]
pub struct NodeReader {
    coins: Vec<CoinCfg>,
    index: CoinIndex,
    from: Option<u64>,
    to: Option<u64>,
    /// Lowest and highest block of the window the statuses had a line for.
    status_span: Option<(u64, u64)>,
    /// Highest status height seen, including lines outside the window.
    highest_status: Option<u64>,
}

// Most coins route to one slot. A Source request may repeat the coin at
// another scale, in which case every slot needs the same input events.
type CoinIndex = FxHashMap<String, smallvec::SmallVec<[usize; 1]>>;

/// One coin a [`NodeReader`] keeps, and what the statuses said about it.
#[derive(Debug, Clone)]
struct CoinCfg {
    coin: String,
    scale: Scale,
    tifs: FxHashMap<u64, Tif>,
    cancels: FxHashMap<u64, RemoveReason>,
    /// Orders the exchange canceled on a schedule (`scheduledCancel`).
    scheduled: FxHashSet<u64>,
    reduce_only: FxHashSet<u64>,
}

impl NodeReader {
    /// A reader for `coin`, whose prices and sizes have `scale`
    /// ([`Scale::perp`] with the coin's `szDecimals`).
    #[must_use]
    pub fn new(coin: &str, scale: Scale) -> Self {
        Self::many(&[(coin, scale)])
    }

    /// A reader for several coins at once, each with its scale: every line
    /// is parsed once and its events split by coin ([`Self::read_many`]).
    /// A coin listed twice is read once.
    #[must_use]
    pub fn many(coins: &[(&str, Scale)]) -> Self {
        Self::configured(coins, false)
    }

    /// Keep results aligned with the checkpoint sets of `Source::load_many`.
    pub(crate) fn for_markets(coins: &[(&str, Scale)]) -> Self {
        Self::configured(coins, true)
    }

    fn configured(coins: &[(&str, Scale)], keep_repeats: bool) -> Self {
        let mut r = Self {
            coins: Vec::with_capacity(coins.len()),
            index: FxHashMap::default(),
            from: None,
            to: None,
            status_span: None,
            highest_status: None,
        };
        for &(coin, scale) in coins {
            if !keep_repeats && r.index.contains_key(coin) {
                continue;
            }
            r.index
                .entry(coin.to_owned())
                .or_default()
                .push(r.coins.len());
            r.coins.push(CoinCfg {
                coin: coin.to_owned(),
                scale,
                tifs: FxHashMap::default(),
                cancels: FxHashMap::default(),
                scheduled: FxHashSet::default(),
                reduce_only: FxHashSet::default(),
            });
        }
        r
    }

    /// Whether the status input contained any nonblank block line.
    /// A block with an empty events list still counts as a line.
    #[must_use]
    pub const fn has_status_lines(&self) -> bool {
        self.highest_status.is_some()
    }

    /// Keep only blocks `from..=to`. To replay from a checkpoint at height
    /// `H`, start at `H + 1`.
    #[must_use]
    pub fn blocks(mut self, from: Option<u64>, to: Option<u64>) -> Self {
        self.from = from;
        self.to = to;
        self
    }

    /// Read the node's order statuses (`--write-order-statuses`, by block)
    /// for exact times in force and cancel reasons. Optional. Successive
    /// calls append to one stream, including across hourly file boundaries.
    ///
    /// As for diffs and fills, a selected block (inside [`Self::blocks`])
    /// must come once and after every block before it in the file: a
    /// repeated or rewound height is an error, even an identical copy.
    /// For files with rewinds, read them through
    /// [`crate::check::WindowReader`] first.
    ///
    /// # Errors
    ///
    /// Returns [`NodeError`] on a malformed line, a selected block that
    /// repeats or comes after a higher one, or selected blocks that do not
    /// increase by one. Statuses that start after the first block read,
    /// stop before the last, or have lines but none in the window are
    /// refused by [`Self::read`] and [`Self::read_many`], which know the
    /// diffs. Statuses with no line at all count as none given.
    pub fn statuses(mut self, r: impl BufRead) -> Result<Self, NodeError> {
        const F: &str = "statuses";
        let mut selected = self.status_span.map(|(_, last)| last);
        for (i, line) in r.lines().enumerate() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let l: Line<&RawValue> = serde_json::from_str(&line).map_err(|e| rec(F, i + 1, e))?;
            let b = l.block_number;
            let before = self.highest_status;
            self.highest_status = Some(before.map_or(b, |h| h.max(b)));
            if self.from.is_some_and(|f| b < f) || self.to.is_some_and(|t| b > t) {
                continue;
            }
            if let Some(h) = before.filter(|&h| h >= b) {
                return Err(rec(
                    F,
                    i + 1,
                    format!("block {b} after block {h}: repeated or rewound statuses"),
                ));
            }
            // The file has a line for every block, also an empty one. A
            // lost line would lose its orders' times in force and cancel
            // reasons without a trace: their adds would be guessed.
            if let Some(p) = selected.filter(|&p| p.checked_add(1) != Some(b)) {
                return Err(rec(
                    F,
                    i + 1,
                    format!("block {b} after block {p}: statuses are missing blocks between"),
                ));
            }
            selected = Some(b);
            self.status_span = Some(
                self.status_span
                    .map_or((b, b), |(lo, hi)| (lo.min(b), hi.max(b))),
            );
            for raw in l.events {
                let st = status_event(raw, i + 1)?;
                if let Some(slots) = self.index.get(st.order.coin) {
                    for &k in slots {
                        note_status(&mut self.coins[k], &st);
                    }
                }
            }
        }
        Ok(self)
    }

    /// Read diffs and fills (both `--batch-by-block`). Each selected diff
    /// block needs one matching fills line, even when its events are empty.
    /// Both streams are read through EOF to detect late repeats. A cut-off
    /// final line beyond the window is ignored during this tail check.
    /// For files with rewinds, use [`crate::check::WindowReader`] first.
    ///
    /// # Errors
    ///
    /// Returns [`NodeError`] if no coin was requested, on a malformed line,
    /// a block number that does not increase by one, or a value that does
    /// not parse at the scale.
    pub fn read(&self, diffs: impl BufRead, fills: impl BufRead) -> Result<NodeData, NodeError> {
        if self.coins.is_empty() {
            return Err(rec("diffs", 0, "read needs at least one coin"));
        }
        let mut all = self.read_many(diffs, fills)?;
        Ok(all.swap_remove(0))
    }

    /// Like [`Self::read`], also returning the heights corresponding to
    /// [`NodeData::paid_taker_blocks`]. Several heights may share one clock.
    ///
    /// # Errors
    ///
    /// As [`Self::read`].
    pub fn read_with_paid_heights(
        &self,
        diffs: impl BufRead,
        fills: impl BufRead,
    ) -> Result<(NodeData, Vec<u64>), NodeError> {
        if self.coins.is_empty() {
            return Err(rec("diffs", 0, "read needs at least one coin"));
        }
        let mut heights = Vec::new();
        let mut all = self.read_tracking(diffs, fills, Some(&mut heights))?;
        Ok((all.swap_remove(0), heights))
    }

    /// [`Self::read`] for every coin of [`Self::many`], in the order given
    /// (repeats dropped), from one pass over the files.
    ///
    /// # Errors
    ///
    /// As [`Self::read`].
    pub fn read_many(
        &self,
        diffs: impl BufRead,
        fills: impl BufRead,
    ) -> Result<Vec<NodeData>, NodeError> {
        self.read_tracking(diffs, fills, None)
    }

    fn read_tracking(
        &self,
        diffs: impl BufRead,
        fills: impl BufRead,
        mut paid_heights: Option<&mut Vec<u64>>,
    ) -> Result<Vec<NodeData>, NodeError> {
        let mut states: Vec<State<'_>> = self
            .coins
            .iter()
            .map(|c| State::new(Cow::Borrowed(c), self.has_status_lines()))
            .collect();
        let n = states.len();
        let mut fills = fills.lines().enumerate();
        let mut fline = String::new();
        let mut pending: Option<(usize, u64)> = None;
        let mut prev_block: Option<u64> = None;
        let mut diffs = diffs.lines().enumerate();
        for (i, line) in diffs.by_ref() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let l: Line<DiffEv> = live_diffs(&line).map_err(|e| rec("diffs", i + 1, e))?;
            let b = l.block_number;
            if let Some(prev) = prev_block {
                if prev.checked_add(1) != Some(b) {
                    return Err(rec(
                        "diffs",
                        i + 1,
                        format!("block {b} follows {prev}: missing or repeated blocks"),
                    ));
                }
            }
            prev_block = Some(b);
            if self.from.is_some_and(|f| b < f) {
                continue;
            }
            if self.to.is_some_and(|t| b > t) {
                break;
            }
            let ts = parse_time_ns(l.block_time).map_err(|e| rec("diffs", i + 1, e))?;
            // Bring the fills to block `b`. The fills file has a line for
            // every block (empty `events` when none), so a block with no
            // line means lost fills, and its trades would read as resizes.
            let mut makers: Vec<Vec<MakerFill>> = (0..n).map(|_| Vec::new()).collect();
            let mut covered = false;
            loop {
                if pending.is_none() {
                    match fills.next() {
                        Some((j, fl)) => {
                            fline = fl?;
                            if fline.trim().is_empty() {
                                continue;
                            }
                            let fb: Line<&RawValue> =
                                serde_json::from_str(&fline).map_err(|e| rec("fills", j + 1, e))?;
                            pending = Some((j, fb.block_number));
                        }
                        None => break,
                    }
                }
                let (j, fb) = pending.expect("set above");
                if fb > b {
                    break;
                }
                // Before the first match the fills file can start earlier
                // than the diffs. After a match, any line at or below b is
                // a repeat or rewind, never a replacement for the match.
                if covered {
                    return Err(rec(
                        "fills",
                        j + 1,
                        format!("block {fb} follows {b}: repeated or rewound fills"),
                    ));
                }
                pending = None;
                if fb == b {
                    covered = true;
                    makers = block_fills(&mut states, &self.index, &fline, j + 1)?;
                    // At the upper bound even the very next line may be
                    // mid-write. Leave it for the tail check below.
                    if self.to == Some(b) {
                        break;
                    }
                }
            }
            if !covered {
                return Err(rec(
                    "fills",
                    0,
                    format!(
                        "no line for block {b}: the fills must cover every block of the \
                         diffs (same hours, --batch-by-block), or trades read as resizes"
                    ),
                ));
            }
            if let Some(heights) = paid_heights.as_mut() {
                if states[0].paid_block {
                    heights.push(b);
                }
            }
            block_diffs(&mut states, &self.index, &l, b, ts, makers, i + 1)?;
            if self.to == Some(b) {
                break;
            }
        }
        if let Some((first, last)) = states.first().and_then(|s| s.first.zip(s.last)) {
            self.statuses_cover(first, last)?;
            // A later restart can still repeat blocks we already used.
            reject_rewinds("diffs", diffs, first, last)?;
            reject_rewinds("fills", fills, first, last)?;
        }
        Ok(states.into_iter().map(State::finish).collect())
    }

    /// The gap check in [`Self::statuses`] sees only holes between two
    /// lines. Statuses that start late or stop early would leave the same
    /// adds to be classed by guess. Statuses with no line at all count as
    /// none given, which the report shows as guessed order types.
    fn statuses_cover(&self, first: u64, last: u64) -> Result<(), NodeError> {
        if !self.has_status_lines()
            || self
                .status_span
                .is_some_and(|(lo, hi)| lo <= first && last <= hi)
        {
            return Ok(());
        }
        let have = self.status_span.map_or_else(
            || "no block of the window".to_owned(),
            |(lo, hi)| format!("blocks {lo} to {hi}"),
        );
        Err(rec(
            "statuses",
            0,
            format!(
                "statuses cover {have}, the diffs cover blocks {first} to {last}: \
                 statuses are missing blocks at the start or end of the window"
            ),
        ))
    }

    /// Read diff and fill files by path (see [`open`]).
    ///
    /// # Errors
    ///
    /// As [`NodeReader::read`].
    pub fn read_files(
        &self,
        diffs: impl AsRef<Path>,
        fills: impl AsRef<Path>,
    ) -> Result<NodeData, NodeError> {
        self.read(open(diffs)?, open(fills)?)
    }
}

/// Inspect only the height on remaining lines, without decoding events.
fn reject_rewinds(
    stream: &'static str,
    lines: impl Iterator<Item = (usize, std::io::Result<String>)>,
    first: u64,
    last: u64,
) -> Result<(), NodeError> {
    #[derive(Deserialize)]
    struct Height {
        block_number: u64,
    }
    let mut lines = lines.peekable();
    while let Some((i, line)) = lines.next() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Height { block_number } = match serde_json::from_str(&line) {
            Ok(h) => h,
            Err(e) if e.is_eof() && lines.peek().is_none() => break,
            Err(e) => return Err(rec(stream, i + 1, e)),
        };
        if (first..=last).contains(&block_number) {
            return Err(rec(
                stream,
                i + 1,
                format!("repeated block {block_number} after block {last}"),
            ));
        }
    }
    Ok(())
}

/// One order status event: `[user, status]` or a bare status.
fn status_event(raw: &RawValue, line: usize) -> Result<StatusEv<'_>, NodeError> {
    match serde_json::from_str::<(IgnoredAny, StatusEv)>(raw.get()) {
        Ok((_, s)) => Ok(s),
        Err(_) => serde_json::from_str(raw.get()).map_err(|e| rec("statuses", line, e)),
    }
}

/// Keep what a status says about an order: its time in force when it
/// opens, its cancel reason when it is canceled. Whether anything was kept.
fn note_status(cfg: &mut CoinCfg, st: &StatusEv<'_>) -> bool {
    // Any status can say an order is reduce-only: one that rested from the
    // seeding checkpoint often shows up only in its `reduceOnlyCanceled`.
    if st.order.reduce_only {
        cfg.reduce_only.insert(st.order.oid);
    }
    match st.status {
        "open" => {
            let Some(t) = st.order.tif.and_then(Tif::parse) else {
                return st.order.reduce_only;
            };
            cfg.tifs.insert(st.order.oid, t);
        }
        "canceled" => {
            cfg.cancels.insert(st.order.oid, RemoveReason::Cancel);
        }
        // A cancel its owner asked for ahead of time, run by the exchange
        // at the head of the block (DESIGN.md section 5, as the Oxford join).
        "scheduledCancel" => {
            cfg.cancels.insert(st.order.oid, RemoveReason::Cancel);
            cfg.scheduled.insert(st.order.oid);
        }
        s if s.ends_with("anceled") => {
            cfg.cancels
                .insert(st.order.oid, RemoveReason::SystemCancel(0));
        }
        _ => return st.order.reduce_only,
    }
    true
}

/// Bytes a hash table that holds `capacity` entries of `T` reserves
/// (estimated, as [`crate::book::Book::heap_bytes`] does).
fn table_bytes<T>(capacity: usize) -> usize {
    if capacity == 0 {
        return 0;
    }
    (capacity * 8 / 7).next_power_of_two() * (size_of::<T>() + 1)
}

/// Parse one block's fills line and split its maker fills by coin.
fn block_fills(
    states: &mut [State<'_>],
    index: &CoinIndex,
    fline: &str,
    line: usize,
) -> Result<Vec<Vec<MakerFill>>, NodeError> {
    let fl: Line<(IgnoredAny, FillEv)> =
        serde_json::from_str(fline).map_err(|e| rec("fills", line, e))?;
    split_fills(states, index, &fl, line)
}

fn split_fills(
    states: &mut [State<'_>],
    index: &CoinIndex,
    fl: &Line<'_, (IgnoredAny, FillEv<'_>)>,
    line: usize,
) -> Result<Vec<Vec<MakerFill>>, NodeError> {
    let mut fs: Vec<Vec<&FillEv>> = vec![Vec::new(); states.len()];
    for (_, f) in &fl.events {
        if let Some(slots) = index.get(f.coin) {
            for &k in slots {
                fs[k].push(f);
            }
        }
    }
    let mut makers = Vec::with_capacity(states.len());
    for (k, st) in states.iter_mut().enumerate() {
        makers.push(st.block_fills(&fs[k], line)?);
    }
    Ok(makers)
}

/// Turn one block's diffs into events, coin by coin.
fn block_diffs(
    states: &mut [State<'_>],
    index: &CoinIndex,
    l: &Line<'_, DiffEv<'_>>,
    b: u64,
    ts: u64,
    makers: Vec<Vec<MakerFill>>,
    line: usize,
) -> Result<(), NodeError> {
    let mut evs: Vec<Vec<&DiffEv>> = vec![Vec::new(); states.len()];
    for e in &l.events {
        if let Some(slots) = index.get(e.coin) {
            for &k in slots {
                evs[k].push(e);
            }
        }
    }
    for ((st, e), m) in states.iter_mut().zip(&evs).zip(makers) {
        st.block(b, ts, e.iter().copied(), m, line)?;
    }
    Ok(())
}

/// What [`LiveDecoder::block`] read from one block's lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DecodedBlock {
    /// Block number.
    pub(crate) block: u64,
    /// Block time, ns since the Unix epoch.
    pub(crate) ts_ns: u64,
}

// Only the parser crosses threads. Keep the original borrowed deserializer
// (including its treatment of escapes and raw JSON), then own its result for
// the handoff. No state, market selection or sequencing leaves the caller.
struct ParsedFill {
    coin: String,
    px: Option<String>,
    side: Option<String>,
    sz: String,
    oid: u64,
    crossed: bool,
    dir: Option<Box<RawValue>>,
    tid: u64,
    twap_id: Option<IgnoredAny>,
    priority_gas: Option<Box<RawValue>>,
}
impl ParsedFill {
    fn view(&self) -> FillEv<'_> {
        FillEv {
            coin: &self.coin,
            px: self.px.as_deref(),
            side: self.side.as_deref(),
            sz: &self.sz,
            oid: self.oid,
            crossed: self.crossed,
            dir: self.dir.as_deref(),
            tid: self.tid,
            twap_id: self.twap_id,
            priority_gas: self.priority_gas.as_deref(),
        }
    }
}
fn parse_fills(bytes: &[u8]) -> Result<Vec<ParsedFill>, NodeError> {
    let f = std::str::from_utf8(bytes).map_err(|e| rec("fills", 0, e))?;
    let line: Line<(IgnoredAny, FillEv)> =
        serde_json::from_str(f).map_err(|e| rec("fills", 0, e))?;
    Ok(line
        .events
        .into_iter()
        .map(|(_, e)| ParsedFill {
            coin: e.coin.to_owned(),
            px: e.px.map(str::to_owned),
            side: e.side.map(str::to_owned),
            sz: e.sz.to_owned(),
            oid: e.oid,
            crossed: e.crossed,
            dir: e.dir.map(ToOwned::to_owned),
            tid: e.tid,
            twap_id: e.twap_id,
            priority_gas: e.priority_gas.map(ToOwned::to_owned),
        })
        .collect())
}
struct FillWorker {
    send: std::sync::mpsc::SyncSender<Vec<u8>>,
    recv: std::sync::mpsc::Receiver<Result<Vec<ParsedFill>, NodeError>>,
}
impl FillWorker {
    fn start() -> Option<Self> {
        let (send, requests) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
        let (responses, recv) = std::sync::mpsc::sync_channel(1);
        // Dropping the decoder closes the request channel and ends this loop.
        std::thread::Builder::new()
            .name("fill-json".into())
            .spawn(move || {
                while let Ok(bytes) = requests.recv() {
                    if responses.send(parse_fills(&bytes)).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { send, recv })
    }
}

/// A [`NodeReader`] that takes one block at a time, for a live tail of a
/// running node ([`crate::live`]). It reads the same lines the same way;
/// it owns its statuses, adds them block by block, and keeps an order's
/// only while the order is in the book: it forgets them when the order
/// leaves, and at the end of the block that brought them when no diff of
/// that block names the order (an IOC or market order, a trigger order, a
/// rejected one: none of them ever gets a `remove`). So it runs for days
/// in memory bounded by the books. A status and the diff it explains are
/// always in the same block.
pub(crate) struct LiveDecoder {
    worker: Option<FillWorker>,
    pub(crate) parallel_threshold: Option<usize>,
    index: CoinIndex,
    states: Vec<State<'static>>,
}

impl LiveDecoder {
    /// A decoder for the coins of `reader` (its block range is ignored).
    pub(crate) fn new(reader: &NodeReader, has_statuses: bool) -> Self {
        Self {
            worker: None,
            parallel_threshold: None,
            index: reader.index.clone(),
            states: reader
                .coins
                .iter()
                .map(|c| State::new(Cow::Owned(c.clone()), has_statuses))
                .collect(),
        }
    }

    pub(crate) fn set_parallel(&mut self, threshold: Option<usize>) {
        self.parallel_threshold = threshold;
        if threshold.is_none() {
            self.worker = None;
        }
    }

    /// Note one block's order statuses; give them before its diffs.
    #[cfg(test)]
    pub(crate) fn statuses(&mut self, line: &[u8]) -> Result<(), NodeError> {
        self.statuses_tracking(line, &mut FxHashMap::default())
    }

    pub(crate) fn statuses_tracking(
        &mut self,
        line: &[u8],
        tracked: &mut FxHashMap<String, Option<u64>>,
    ) -> Result<(), NodeError> {
        let l: Line<&RawValue> = serde_json::from_slice(line).map_err(|e| rec("statuses", 0, e))?;
        for raw in l.events {
            let st = status_event(raw, 0)?;
            if !tracked.is_empty() {
                if let Some(c) = st
                    .order
                    .cloid
                    .and_then(|c| serde_json::from_str::<Cow<str>>(c.get()).ok())
                {
                    if let Some(slot) = tracked.get_mut(&c.to_ascii_lowercase()) {
                        if st.status == "open" || slot.is_none() {
                            *slot = Some(st.order.oid);
                        }
                    }
                }
            }
            if let Some(slots) = self.index.get(st.order.coin) {
                for &k in slots {
                    let state = &mut self.states[k];
                    if note_status(state.r.to_mut(), &st) {
                        state.noted.insert(st.order.oid);
                    }
                }
            }
        }
        Ok(())
    }

    /// Decode one block from its diffs line and its fills line, which must
    /// be for the same block.
    pub(crate) fn block(&mut self, diffs: &[u8], fills: &[u8]) -> Result<DecodedBlock, NodeError> {
        let decoded = if self
            .parallel_threshold
            .is_some_and(|limit| diffs.len().min(fills.len()) >= limit)
        {
            self.decode_parallel(diffs, fills)
        } else {
            self.decode(diffs, fills)
        };
        for st in &mut self.states {
            st.forget_off_book();
        }
        decoded
    }

    // Never mutate either state while parsing. On failure preserve the serial
    // error order, including an invalid diff timestamp before a fill error.
    fn decode_parallel(&mut self, diffs: &[u8], fills: &[u8]) -> Result<DecodedBlock, NodeError> {
        if self.worker.is_none() {
            self.worker = FillWorker::start();
        }
        let Some(worker) = &self.worker else {
            return self.decode(diffs, fills);
        };
        if worker.send.send(fills.to_vec()).is_err() {
            self.worker = None;
            return self.decode(diffs, fills);
        }
        let parsed = std::str::from_utf8(diffs)
            .ok()
            .and_then(|s| serde_json::from_str::<Line<DiffEv>>(s).ok());
        // Always consume the response, even on a bad diff. A reply must
        // never leak into the next block. Fall back before mutating state.
        let Ok(result) = worker.recv.recv() else {
            self.worker = None;
            return self.decode(diffs, fills);
        };
        let Some(l) = parsed else {
            return self.decode(diffs, fills);
        };
        let b = l.block_number;
        let ts = parse_time_ns(l.block_time).map_err(|e| rec("diffs", 0, e))?;
        let owned = result?;
        let fl = Line {
            block_number: b,
            block_time: l.block_time,
            events: owned.iter().map(|x| (IgnoredAny, x.view())).collect(),
        };
        let makers = split_fills(&mut self.states, &self.index, &fl, 0)?;
        block_diffs(&mut self.states, &self.index, &l, b, ts, makers, 0)?;
        Ok(DecodedBlock {
            block: b,
            ts_ns: ts,
        })
    }

    /// Bytes reserved for what the statuses said of the orders in the
    /// books (estimated).
    pub(crate) fn status_bytes(&self) -> usize {
        self.states
            .iter()
            .map(|st| {
                let c = &st.r;
                table_bytes::<(u64, Tif)>(c.tifs.capacity())
                    + table_bytes::<(u64, RemoveReason)>(c.cancels.capacity())
                    + table_bytes::<u64>(c.scheduled.capacity())
                    + table_bytes::<u64>(c.reduce_only.capacity())
                    + table_bytes::<u64>(st.noted.capacity())
            })
            .sum()
    }

    fn decode(&mut self, diffs: &[u8], fills: &[u8]) -> Result<DecodedBlock, NodeError> {
        let s = std::str::from_utf8(diffs).map_err(|e| rec("diffs", 0, e))?;
        let l: Line<DiffEv> = live_diffs(s).map_err(|e| rec("diffs", 0, e))?;
        let b = l.block_number;
        let ts = parse_time_ns(l.block_time).map_err(|e| rec("diffs", 0, e))?;
        let f = std::str::from_utf8(fills).map_err(|e| rec("fills", 0, e))?;
        if let [state] = self.states.as_mut_slice() {
            let fl: Line<(IgnoredAny, FillEv)> =
                serde_json::from_str(f).map_err(|e| rec("fills", 0, e))?;
            let fills: smallvec::SmallVec<[_; 8]> = fl
                .events
                .iter()
                .filter_map(|(_, e)| self.index.contains_key(e.coin).then_some(e))
                .collect();
            let makers = state.block_fills(&fills, 0)?;
            let diffs = l.events.iter().filter(|e| self.index.contains_key(e.coin));
            state.block(b, ts, diffs, makers, 0)?;
            return Ok(DecodedBlock {
                block: b,
                ts_ns: ts,
            });
        }
        let makers = block_fills(&mut self.states, &self.index, f, 0)?;
        block_diffs(&mut self.states, &self.index, &l, b, ts, makers, 0)?;
        Ok(DecodedBlock {
            block: b,
            ts_ns: ts,
        })
    }

    /// Hand out coin `k`'s events decoded so far (their `seq` keeps
    /// counting across calls), its unmatched maker fills since the last
    /// call with the first one's order, and whether a taker of those
    /// blocks paid a priority fee, with the ones that did.
    pub(crate) fn take(
        &mut self,
        k: usize,
        out: &mut Vec<Event>,
        takers: &mut Vec<PaidTaker>,
    ) -> (Option<(usize, u64)>, bool) {
        let st = &mut self.states[k];
        st.seq_base += st.events.len() as u64;
        out.clear();
        std::mem::swap(out, &mut st.events);
        let paid = !st.paid_taker_blocks.is_empty();
        st.paid_taker_blocks.clear();
        takers.clear();
        std::mem::swap(takers, &mut st.paid_takers);
        let n = std::mem::take(&mut st.report.fills_unmatched);
        (st.unmatched_oid.take().map(|oid| (n, oid)), paid)
    }

    /// Counts so far for coin `k`.
    pub(crate) fn report(&self, k: usize) -> &NodeReport {
        &self.states[k].report
    }
}

/// A maker fill waiting for its `update` diff.
struct MakerFill {
    oid: u64,
    px: Option<Px>,
    side: Option<Side>,
    sz: Sz,
    class: Class,
    /// The order that took it.
    taker: Option<u64>,
    /// Either side's `dir` says it was no book trade ([`off_book`]).
    off_book: bool,
}

struct State<'r> {
    /// Borrowed for a batch read; owned by a [`LiveDecoder`], which adds
    /// statuses block by block and forgets an order's once it is removed.
    r: Cow<'r, CoinCfg>,
    /// Events already handed out by [`LiveDecoder::take`]: keeps `seq`
    /// counting across them.
    seq_base: u64,
    has_statuses: bool,
    paid_block: bool,
    paid_taker_blocks: Vec<u64>,
    paid_takers: Vec<PaidTaker>,
    /// The current block's paying taker orders: (oid, fee, notional).
    paying: Vec<(u64, f64, f64)>,
    first: Option<u64>,
    last: Option<u64>,
    events: Vec<Event>,
    report: NodeReport,
    /// The first order counted in `fills_unmatched` since the last
    /// [`LiveDecoder::take`].
    unmatched_oid: Option<u64>,
    /// Oids that traded as the aggressor in the current block.
    takers: FxHashSet<u64>,
    /// Orders emptied by a fill: their remove is a fill's.
    /// With the class, the order that emptied it.
    emptied: FxHashMap<u64, (Class, Option<u64>)>,
    /// Orders the statuses of the current block told a [`LiveDecoder`]
    /// something about, less those a diff of the block has named.
    noted: FxHashSet<u64>,
}

impl<'r> State<'r> {
    fn new(r: Cow<'r, CoinCfg>, has_statuses: bool) -> Self {
        Self {
            r,
            seq_base: 0,
            has_statuses,
            paid_block: false,
            paid_taker_blocks: Vec::new(),
            paid_takers: Vec::new(),
            paying: Vec::new(),
            first: None,
            last: None,
            events: Vec::new(),
            report: NodeReport::default(),
            unmatched_oid: None,
            takers: FxHashSet::default(),
            emptied: FxHashMap::default(),
            noted: FxHashSet::default(),
        }
    }

    /// Forget what the statuses of the block just read said of the orders
    /// none of its diffs named. Such an order is not in the book, so no
    /// `remove` will ever come to forget it by.
    fn forget_off_book(&mut self) {
        if let Cow::Owned(c) = &mut self.r {
            for oid in self.noted.drain() {
                c.tifs.remove(&oid);
                c.cancels.remove(&oid);
                c.scheduled.remove(&oid);
                c.reduce_only.remove(&oid);
            }
        }
    }

    fn block_fills(&mut self, fills: &[&FillEv], line: usize) -> Result<Vec<MakerFill>, NodeError> {
        self.takers.clear();
        self.paying.clear();
        let mut taker_class: FxHashMap<u64, (Class, Option<&RawValue>, u64)> = FxHashMap::default();
        for f in fills {
            if f.crossed {
                if let Some(gas) = gas_paid(f.priority_gas) {
                    self.report.priority_fills += 1;
                    self.paid_block = true;
                    // NaN for a price or size that does not parse: the
                    // order's rate is then unknown.
                    let num = |x: &str| x.parse::<f64>().unwrap_or(f64::NAN);
                    let notional = num(f.px.unwrap_or_default()) * num(f.sz);
                    match self.paying.iter_mut().find(|p| p.0 == f.oid) {
                        Some(p) => {
                            p.1 += gas;
                            p.2 += notional;
                        }
                        None => self.paying.push((f.oid, gas, notional)),
                    }
                }
                self.takers.insert(f.oid);
                let c = if f.twap_id.is_some() {
                    Class::Lead
                } else {
                    Class::Taker
                };
                taker_class.insert(f.tid, (c, f.dir, f.oid));
            }
        }
        let mut out = Vec::new();
        for f in fills {
            if f.crossed {
                continue;
            }
            let sz = self
                .r
                .scale
                .parse_sz(f.sz)
                .map_err(|e| rec("fills", line, format!("oid {}: {e}", f.oid)))?;
            let (class, taker_dir, taker) = taker_class
                .get(&f.tid)
                .map_or((Class::Taker, None, None), |&(c, d, t)| (c, d, Some(t)));
            // A transfer away from the book must never turn a coincident
            // resize into an execution, even if its oid and quantity match.
            if known_transfer(taker_dir) || known_transfer(f.dir) {
                self.report.fills_off_book += 1;
                continue;
            }
            let px =
                f.px.map(|p| self.r.scale.parse_px(p))
                    .transpose()
                    .map_err(|e| rec("fills", line, format!("oid {}: {e}", f.oid)))?;
            let side = f
                .side
                .map(|s| {
                    parse_side(s).ok_or_else(|| {
                        rec("fills", line, format!("oid {}: invalid side {s}", f.oid))
                    })
                })
                .transpose()?;
            out.push(MakerFill {
                oid: f.oid,
                px,
                side,
                sz,
                class,
                taker,
                off_book: off_book(taker_dir) || off_book(f.dir),
            });
        }
        Ok(out)
    }

    fn block<'a, 'b: 'a>(
        &mut self,
        height: u64,
        ts: u64,
        evs: impl Iterator<Item = &'a DiffEv<'b>>,
        maker: Vec<MakerFill>,
        line: usize,
    ) -> Result<(), NodeError> {
        const F: &str = "diffs";
        self.first.get_or_insert(height);
        self.last = Some(height);
        self.report.blocks += 1;
        let mut maker: VecDeque<MakerFill> = maker.into();
        let before = self.events.len();
        // The user and side of the previous event when it was a remove no
        // status explained as anything but a cancel: if the same user adds
        // on the same side next, the two are the halves of a modify.
        let mut prev_remove: Option<(&str, Side)> = None;
        // The taker order behind the previous event, and the last event of
        // each paying one.
        let mut taker: Option<u64> = None;
        let mut last_seq: FxHashMap<u64, u64> = FxHashMap::default();
        for e in evs {
            if !self.noted.is_empty() {
                self.noted.remove(&e.oid);
            }
            let bad = |err: &dyn fmt::Display| rec(F, line, format!("oid {}: {err}", e.oid));
            let side = parse_side(e.side).ok_or_else(|| bad(&format!("side {:?}", e.side)))?;
            let px = self.r.scale.parse_px(e.px).map_err(|err| bad(&err))?;
            let (kind, class, by) = match e.raw_book_diff.body().map_err(|err| bad(&err))? {
                None => self.remove_kind(e.oid),
                Some(DiffBody::New(n)) => {
                    let (kind, class) = self.new_kind(e.oid, &n).map_err(|err| bad(&err))?;
                    (kind, class, None)
                }
                Some(DiffBody::Update(u)) => self
                    .update_kind(e.oid, side, px, &u, &mut maker)
                    .map_err(|err| bad(&err))?,
            };
            // A side effect has no category of its own: an order the
            // matching engine cancels or clips takes the class of the event
            // before it in the block (DESIGN.md section 7, as the Oxford
            // join), the head of the block when it comes first.
            let class = match kind {
                EventKind::Resize { .. }
                | EventKind::Remove {
                    reason: RemoveReason::SystemCancel(_),
                } => self.events[before..]
                    .last()
                    .map_or(Class::Lead, |p| p.class),
                _ => {
                    taker = by;
                    class
                }
            };
            if let Some(t) = taker.filter(|t| self.paying.iter().any(|p| p.0 == *t)) {
                last_seq.insert(t, self.seq_base + self.events.len() as u64);
            }
            let removed = match kind {
                EventKind::Remove {
                    reason: RemoveReason::Unknown | RemoveReason::Cancel,
                } if class == Class::Cancel => e.user.as_deref().map(|u| (u, side)),
                _ => None,
            };
            if matches!(kind, EventKind::Add { .. })
                && prev_remove.is_some_and(|p| Some(p) == e.user.as_deref().map(|u| (u, side)))
            {
                // A modify runs as one action, sorted by its new order's
                // time in force: both halves take the new order's class.
                if let Some(r) = self.events.last_mut() {
                    r.class = class;
                }
                self.report.modify_halves += 1;
            }
            prev_remove = removed;
            self.events.push(Event {
                ts_ns: ts,
                block: Some(height),
                seq: self.seq_base + self.events.len() as u64,
                oid: e.oid,
                side,
                px,
                kind,
                class,
            });
        }
        for m in maker {
            if m.off_book {
                self.report.fills_off_book += 1;
            } else {
                self.report.fills_unmatched += 1;
                self.unmatched_oid.get_or_insert(m.oid);
            }
        }
        let from = self.paid_takers.len();
        for (oid, gas, notional) in self.paying.drain(..) {
            if let Some(&last_seq) = last_seq.get(&oid) {
                self.paid_takers.push(PaidTaker {
                    ts_ns: ts,
                    oid,
                    last_seq,
                    gas,
                    notional,
                });
            }
        }
        self.paid_takers[from..].sort_unstable_by_key(|t| t.last_seq);
        if std::mem::take(&mut self.paid_block) {
            self.paid_taker_blocks.push(ts);
        }
        if self.events.len() > before {
            self.report.blocks_with_events += 1;
        }
        self.takers.clear();
        Ok(())
    }

    /// The remove's kind and class, and for one that a fill emptied the
    /// order that took it.
    fn remove_kind(&mut self, oid: u64) -> (EventKind, Class, Option<u64>) {
        let out = self.remove_kind_inner(oid);
        // A live decoder runs for days: forget what the statuses said about
        // an order once it leaves the book (oids are never reused).
        if let Cow::Owned(c) = &mut self.r {
            c.tifs.remove(&oid);
            c.cancels.remove(&oid);
            c.scheduled.remove(&oid);
            c.reduce_only.remove(&oid);
        }
        out
    }

    fn remove_kind_inner(&mut self, oid: u64) -> (EventKind, Class, Option<u64>) {
        if let Some((class, taker)) = self.emptied.remove(&oid) {
            let reason = RemoveReason::Fill;
            return (EventKind::Remove { reason }, class, taker);
        }
        let reason = if let Some(&r) = self.r.cancels.get(&oid) {
            r
        } else {
            self.report.removes_unexplained += usize::from(self.has_statuses);
            RemoveReason::Unknown
        };
        // A cancel by the matching engine gets its class in `block`.
        let class = if self.r.scheduled.contains(&oid) {
            Class::Lead
        } else {
            Class::Cancel
        };
        (EventKind::Remove { reason }, class, None)
    }

    fn new_kind(&mut self, oid: u64, n: &NewBody) -> Result<(EventKind, Class), NumError> {
        let sz = self.r.scale.parse_sz(n.sz)?;
        let class = if n.insert_before.is_some() {
            self.report.insert_before += 1;
            Class::Maker
        } else if self.takers.contains(&oid) {
            Class::Taker
        } else {
            match self.r.tifs.get(&oid) {
                Some(Tif::Alo) => Class::Maker,
                Some(_) => Class::Taker,
                None => {
                    self.report.adds_tif_guessed += 1;
                    Class::Maker
                }
            }
        };
        let insert_before = n.insert_before;
        Ok((EventKind::Add { sz, insert_before }, class))
    }

    fn update_kind(
        &mut self,
        oid: u64,
        side: Side,
        px: Px,
        u: &UpdateBody,
        maker: &mut VecDeque<MakerFill>,
    ) -> Result<(EventKind, Class, Option<u64>), NumError> {
        let before = self.r.scale.parse_sz(u.orig_sz)?;
        let after = self.r.scale.parse_sz(u.new_sz)?;
        let cut = before.0.checked_sub(after.0);
        let hit = maker.iter().position(|m| {
            m.oid == oid
                && m.sz.0 != 0
                && Some(m.sz.0) == cut
                && m.side.is_none_or(|s| s == side)
                && m.px.is_none_or(|p| p == px)
        });
        Ok(if let Some(m) = hit.and_then(|k| maker.remove(k)) {
            self.report.fills += 1;
            if after.0 == 0 {
                self.emptied.insert(oid, (m.class, m.taker));
            }
            (EventKind::Fill { before, after }, m.class, m.taker)
        } else {
            self.report.resizes += 1;
            if self.r.reduce_only.contains(&oid) {
                self.report.resizes_reduce_only += 1;
            }
            (EventKind::Resize { before, after }, Class::Taker, None)
        })
    }

    fn finish(self) -> NodeData {
        let mut report = self.report;
        report.events = self.events.len();
        NodeData {
            coin: self.r.coin.clone(),
            scale: self.r.scale,
            blocks: self.first.zip(self.last),
            events: self.events,
            paid_taker_blocks: self.paid_taker_blocks,
            paid_takers: self.paid_takers,
            report,
        }
    }
}

fn violation(check: &'static str, seq: Option<u64>, oid: Option<u64>, detail: String) -> Violation {
    Violation {
        check,
        seq,
        oid,
        detail,
        context: String::new(),
    }
}

/// Most size cuts allowed per trade read: one in twenty `update` diffs.
/// Cuts with no fill are rare in node data (9 of 940 updates in the public
/// fixture); a missing fill turns a trade into one, which the checkpoint
/// cannot see because the book ends the same.
pub const MAX_RESIZE_SHARE: f64 = 0.05;

/// Refuse data whose fills do not explain its trades: any maker fill with
/// no `update` diff, or more size cuts than [`MAX_RESIZE_SHARE`] of updates.
/// Cuts on reduce-only orders are left out of that share: one account's
/// reduce-only quotes shrinking with its position made 137 of 143 cuts in a
/// 12-minute ETH window (2026-12-16), and the fills there were complete.
fn check_fills(r: &NodeReport) -> Result<(), Violation> {
    if r.fills_unmatched > 0 {
        return Err(violation(
            "fills",
            None,
            None,
            format!(
                "{} maker fills have no matching update diff: the fills and diffs disagree",
                r.fills_unmatched
            ),
        ));
    }
    let unexplained = r.resizes.saturating_sub(r.resizes_reduce_only);
    let updates = r.fills + unexplained;
    #[allow(clippy::cast_precision_loss)]
    if updates > 0 && unexplained as f64 > MAX_RESIZE_SHARE * updates as f64 {
        return Err(violation(
            "fills",
            None,
            None,
            format!(
                "{unexplained} of {updates} update diffs have no fill (over {:.0}%): fills are \
                 missing, so trades would read as size cuts",
                MAX_RESIZE_SHARE * 100.0
            ),
        ));
    }
    Ok(())
}

/// The seeding checkpoint and the blocks read, checked to fit together.
fn seed_and_window<'c>(
    data: &NodeData,
    checkpoints: &'c [Checkpoint],
) -> Result<(&'c Checkpoint, u64, u64), Violation> {
    let Some(seed) = checkpoints.first() else {
        return Err(violation(
            "seed",
            None,
            None,
            "no checkpoint: node data needs one to start from".into(),
        ));
    };
    let Some((first, last)) = data.blocks else {
        return Err(violation(
            "seed",
            None,
            None,
            format!(
                "no blocks read after the checkpoint at {}: the files do not reach it",
                seed.height
            ),
        ));
    };
    {
        if seed.height.checked_add(1) != Some(first) {
            return Err(violation(
                "seed",
                None,
                None,
                format!(
                    "checkpoint is the book after block {}, so the data must start at block {}, \
                     not {first}",
                    seed.height,
                    seed.height.saturating_add(1)
                ),
            ));
        }
    }
    Ok((seed, first, last))
}

/// The most orders resting at once, and the most distinct levels per side,
/// over the replay: room to pre-size the book so the hot path does not
/// allocate.
fn peaks(seed: &Checkpoint, events: &[Event]) -> (usize, usize) {
    let mut live = seed.len();
    let mut peak = live;
    let mut levels: FxHashSet<(bool, i64)> =
        FxHashSet::with_capacity_and_hasher(seed.len(), FxBuildHasher);
    for o in seed.bids.iter().chain(&seed.asks) {
        levels.insert((o.side == Side::Bid, o.px.0));
    }
    for e in events {
        match e.kind {
            EventKind::Add { .. } => {
                live += 1;
                peak = peak.max(live);
                levels.insert((e.side == Side::Bid, e.px.0));
            }
            EventKind::Remove { .. } => live = live.saturating_sub(1),
            _ => {}
        }
    }
    (peak, levels.len())
}

/// Reconcile node data against checkpoints, then return a fresh replay of
/// it and the reading counts.
///
/// `checkpoints[0]` seeds the book and must be the book after the block
/// before `data`'s first block. Every later checkpoint inside the data must
/// equal the replayed book exactly after its block: the same orders, sizes
/// and queue order. Checkpoints outside the data window are ignored.
/// At least one must be inside it. The replay ends
/// at the last checkpoint compared ([`NodeReport::verified_to`]): blocks
/// after it were never checked and are left out
/// ([`NodeReport::blocks_unchecked`]).
///
/// # Errors
///
/// Returns the first [`Violation`]: a seeding problem, a book error (a
/// remove or update of an unknown order, a size that does not match, an
/// `insertBefore` naming an order not at that level), a broken book
/// invariant, or a checkpoint mismatch.
pub fn verified_replay<'a>(
    data: &'a NodeData,
    checkpoints: &[Checkpoint],
    cfg: ReplayConfig,
) -> Result<(Reconciled<'a>, NodeReport), Violation> {
    let cfg = ReplayConfig {
        check_heights: false,
        ..cfg
    };
    let (seed, first, last) = seed_and_window(data, checkpoints)?;
    check_fills(&data.report)?;
    let (orders, levels) = peaks(seed, &data.events);
    let book = seed
        .book(orders, levels)
        .map_err(|e| violation("seed", None, None, e))?;
    let start = book.clone();
    let mut later: Vec<&Checkpoint> = checkpoints[1..]
        .iter()
        .filter(|c| (first..=last).contains(&c.height))
        .collect();
    later.sort_by_key(|c| c.height);
    let Some(end) = later.last() else {
        return Err(violation(
            "checkpoint",
            None,
            None,
            format!(
                "no checkpoint after the seed falls in blocks {first}..={last}, so nothing \
                 was verified: give one at a block the files reach"
            ),
        ));
    };
    let mut book = book;
    let mut i = 0;
    let events = &data.events;
    // Walk block by block, including checkpoints at blocks with no events.
    for c in &later {
        while i < events.len() && events[i].block.is_some_and(|b| b <= c.height) {
            let e = &events[i];
            book.apply(e)
                .map_err(|err| violation("book", Some(e.seq), Some(e.oid), err.to_string()))?;
            i += 1;
        }
        book.check_structure()
            .map_err(|err| violation("structure", None, None, err))?;
        if let Some(d) = c.difference(&book) {
            return Err(violation(
                "checkpoint",
                None,
                None,
                format!(
                    "book after block {} differs from the node's checkpoint: {d}",
                    c.height
                ),
            ));
        }
    }
    // Blocks after the last checkpoint compared were never checked: the
    // replay ends at that checkpoint, and the report says what was left.
    let kept = &events[..i];
    let mut report = data.report.clone();
    report.blocks_unchecked = blocks_in(&events[i..]);
    report.checkpoints_checked = later.len();
    report.verified_to = end.height;
    report.seeds = seed.len();
    let rec_report = crate::reconcile::Report {
        events: kept.len(),
        blocks: blocks_in(kept),
        whole_book_checks: later.len(),
        seeds: seed.len(),
        ..Default::default()
    };
    Ok((
        Reconciled::new(Replay::new(start, kept, cfg), rec_report),
        report,
    ))
}

/// Distinct blocks among `events`, which are in block order.
fn blocks_in(events: &[Event]) -> usize {
    let mut n = 0;
    let mut prev = None;
    for e in events {
        if e.block != prev {
            n += 1;
            prev = e.block;
        }
    }
    n
}

/// "No book for this coin", naming the coin meant when only the HIP-3 dex
/// prefix is missing (`GOLD` for `xyz:GOLD`).
fn no_book<'a>(coin: &str, coins: impl Iterator<Item = &'a str>) -> String {
    let suffix = format!(":{coin}");
    let near: Vec<&str> = coins.filter(|c| c.ends_with(&suffix)).collect();
    match near.as_slice() {
        [] => format!("no {coin} book"),
        [one] => {
            format!("no {coin} book; did you mean {one}? (HIP-3 coins carry their dex prefix)")
        }
        many => format!(
            "no {coin} book; HIP-3 coins carry their dex prefix: {}",
            many.join(", ")
        ),
    }
}

/// Add the likely cause to a size or price that has more decimals than the
/// coin's scale allows: a wrong `szDecimals`.
fn sz_hint(coin: &str, e: impl std::fmt::Display) -> String {
    let e = e.to_string();
    if e.contains("too many decimals") {
        format!(
            "{e} (is szDecimals for {coin} right? It comes from the meta info request; \
             HIP-3 coins need \"dex\" in that request)"
        )
    } else {
        e
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_files_are_held_to_their_limit() {
        use crate::unpack::{LIMIT, tests as unpack};
        use ruzstd::encoding::{CompressionLevel, compress_to_vec};
        let dir = tempfile::tempdir().unwrap();
        let text = unpack::text();
        let zst = compress_to_vec(&text[..], CompressionLevel::Fastest);
        for (name, bytes) in [("16.gz", unpack::packed()), ("16.zst", zst)] {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes).unwrap();
            let read = |limit| {
                let f = std::fs::File::open(&p).unwrap();
                let mut out = Vec::new();
                let mut r = open_within(f, &p, limit).unwrap();
                r.read_to_end(&mut out).map(|_| out)
            };
            assert_eq!(read(LIMIT).unwrap(), text, "{name}");
            let e = read(unpack::TIGHT).unwrap_err();
            assert_eq!(e.kind(), std::io::ErrorKind::InvalidData, "{name}: {e}");
            assert!(e.to_string().contains("times its size"), "{name}: {e}");
        }
    }

    #[test]
    fn missing_book_names_the_hip3_coin() {
        assert_eq!(
            no_book("GOLD", ["SOL", "xyz:GOLD"].into_iter()),
            "no GOLD book; did you mean xyz:GOLD? (HIP-3 coins carry their dex prefix)"
        );
        assert_eq!(no_book("BTC", ["SOL"].into_iter()), "no BTC book");
        assert!(
            sz_hint("SOL", "too many decimals for scale: \"1.234\"").contains("szDecimals for SOL")
        );
        assert_eq!(sz_hint("SOL", "other"), "other");
    }

    #[test]
    fn times_parse_exactly() {
        assert_eq!(parse_time_ns("1970-01-01T00:00:00").unwrap(), 0);
        assert_eq!(
            parse_time_ns("2026-12-16T19:16:30.966113088").unwrap(),
            1_797_448_590_966_113_088
        );
        assert_eq!(
            parse_time_ns("2024-07-26T08:26:25.899").unwrap(),
            1_721_982_385_899_000_000
        );
        assert!(parse_time_ns("2024-13-01T00:00:00").is_err());
        assert!(parse_time_ns("2024-07-26 08:26:25").is_err());
    }

    #[test]
    fn node_times_cover_gregorian_dates_and_unsigned_nanoseconds() {
        for (text, expected) in [
            ("1970-01-01T00:00:00.1Z", 100_000_000),
            ("2000-02-29T00:00:00", 951_782_400_000_000_000),
            ("2262-04-11T23:47:16.854775808", 1_u64 << 63),
            ("2554-07-21T23:34:33.709551615Z", u64::MAX),
        ] {
            assert_eq!(parse_time_ns(text).unwrap(), expected, "{text}");
        }
        for bad in [
            "1969-12-31T23:59:59.999999999",
            "2025-02-30T00:00:00",
            "2025-04-31T00:00:00",
            "2100-02-29T00:00:00",
            "2025-12-01T00:00x00",
            "2025-12-01T00:00:60",
            "2025-12-01T00:00:00Z",
            "2025-12-01T00:00:00.Z",
            "2025-12-01T00:00:00.1ZZ",
            "2025-12-01T00:00:00.1234567890Z",
            "202é-12-01T00:00:00",
            "2554-07-21T23:34:33.709551616",
            "9999-01-01T00:00:00",
        ] {
            assert!(parse_time_ns(bad).is_err(), "{bad}");
        }
    }

    const CK: &str = r#"[["SOL",[[
        {"coin":"SOL","side":"B","limitPx":"10.0","sz":"1.0","oid":1,"timestamp":5,"isTrigger":false,"tif":"Alo"},
        {"coin":"SOL","side":"B","limitPx":"10.0","sz":"2.0","oid":2,"timestamp":6,"isTrigger":false,"tif":"Gtc"},
        {"coin":"SOL","side":"B","limitPx":"9.0","sz":"1.0","oid":3,"timestamp":7,"isTrigger":true,"tif":null}
      ],[
        {"coin":"SOL","side":"A","limitPx":"11.0","sz":"3.0","oid":4,"timestamp":8,"isTrigger":false,"tif":"Gtc"}
      ]]]]"#;

    fn line(b: u64, events: &str) -> String {
        format!(
            r#"{{"local_time":"x","block_time":"2026-12-16T00:00:{:02}.5","block_number":{b},"events":[{}]}}"#,
            b % 60,
            events.replace('\n', " ")
        )
    }

    fn data(diffs: &[String], fills: &[String]) -> NodeData {
        NodeReader::new("SOL", Scale::perp(2))
            .read(diffs.join("\n").as_bytes(), fills.join("\n").as_bytes())
            .unwrap()
    }

    #[test]
    fn seeding_keeps_fifo_at_every_price_and_checks_the_input_order() {
        let orders = |side, prices: [i64; 6], start: u64| {
            prices
                .into_iter()
                .zip(start..)
                .map(|(px, oid)| CheckpointOrder {
                    oid,
                    side,
                    px: Px(px),
                    sz: Sz(oid),
                    tif: None,
                    ts_ms: None,
                })
                .collect()
        };
        let mut ck = Checkpoint {
            height: 55,
            bids: orders(Side::Bid, [99, 99, 98, 97, 97, 97], 10),
            asks: orders(Side::Ask, [100, 100, 100, 102, 104, 104], 20),
        };
        let mut book = ck.book(0, 0).unwrap();
        book.check_structure().unwrap();
        assert_eq!(book.snapshot(), ck.snapshot());
        // A later insertBefore still addresses the correct order and level.
        book.add(40, Side::Ask, Px(104), Sz(3), Some(25)).unwrap();
        assert_eq!(
            book.snapshot().asks[2].1,
            [(24, Sz(24)), (40, Sz(3)), (25, Sz(25))]
        );
        ck.bids.swap(0, 5);
        assert!(ck.book(0, 0).err().unwrap().contains("not sorted"));
        ck.bids.swap(0, 5);
        ck.asks.swap(0, 5);
        assert!(ck.book(0, 0).err().unwrap().contains("not sorted"));
        ck.asks.swap(0, 5);
        ck.asks[0].oid = ck.bids[5].oid;
        assert!(ck.book(0, 0).is_err());
        ck.asks.clear();
        assert_eq!(ck.book(0, 0).unwrap().snapshot(), ck.snapshot());
    }

    #[test]
    fn checkpoint_skips_trigger_orders_and_keeps_queue_order() {
        let c = read_checkpoint(CK.as_bytes(), "SOL", Scale::perp(2), Some(100)).unwrap();
        assert_eq!(c.bids.iter().map(|o| o.oid).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(c.asks.len(), 1);
        assert_eq!(c.bids[0].tif, Some(Tif::Alo));
        assert!(read_checkpoint(CK.as_bytes(), "SOL", Scale::perp(2), None).is_err());
        assert!(read_checkpoint(CK.as_bytes(), "BTC", Scale::perp(2), Some(1)).is_err());
    }

    #[test]
    fn info_server_snapshot_reads_the_same() {
        let info = r#"{"height":100,"books":[["SOL",{"book_orders":[
            [["0x01",{"coin":"SOL","side":"B","limitPx":"10.0","sz":"1.0","oid":1,"isTrigger":false,"tif":"Alo"}],
             ["0x02",{"coin":"SOL","side":"B","limitPx":"10.0","sz":"2.0","oid":2,"isTrigger":false,"tif":"Gtc"}]],
            [["0x03",{"coin":"SOL","side":"A","limitPx":"11.0","sz":"3.0","oid":4,"isTrigger":false,"tif":"Gtc"}]]
          ],"untriggered_orders":[]}]]}"#;
        let a = read_checkpoint(info.as_bytes(), "SOL", Scale::perp(2), None).unwrap();
        // The shape the node writes with includeHeightInOutput: [height, books].
        let arr = info
            .replacen(r#"{"height":100,"books":"#, "[\n100,\n", 1)
            .trim_end()
            .strip_suffix('}')
            .unwrap()
            .to_owned()
            + "]";
        let c = read_checkpoint(arr.as_bytes(), "SOL", Scale::perp(2), None).unwrap();
        assert_eq!(c.height, 100);
        assert_eq!(c.snapshot(), a.snapshot());
        // What a mainnet node writes: [height, [[coin, [bids, asks]]]],
        // multi-line, orders bare or with their user.
        let node = format!("[\n  100,\n  {CK}\n]");
        let node_ck = read_checkpoint(node.as_bytes(), "SOL", Scale::perp(2), None).unwrap();
        let plain = read_checkpoint(CK.as_bytes(), "SOL", Scale::perp(2), Some(100)).unwrap();
        assert_eq!(
            (node_ck.height, node_ck.snapshot()),
            (100, plain.snapshot())
        );
        let users = r#"[100, [["SOL", [[["0xa", {"coin":"SOL","side":"B","limitPx":"10.0","sz":"1.0","oid":1,"isTrigger":false}]], [{"coin":"SOL","side":"A","limitPx":"11.0","sz":"3.0","oid":4,"isTrigger":false}]]]]]"#;
        let users_ck = read_checkpoint(users.as_bytes(), "SOL", Scale::perp(2), None).unwrap();
        assert_eq!((users_ck.bids[0].oid, users_ck.asks[0].oid), (1, 4));
        assert!(read_checkpoint(node.as_bytes(), "SOL", Scale::perp(2), Some(99)).is_err());
        let b = read_checkpoint(CK.as_bytes(), "SOL", Scale::perp(2), Some(100)).unwrap();
        assert_eq!(a.snapshot(), b.snapshot());
        assert!(read_checkpoint(info.as_bytes(), "SOL", Scale::perp(2), Some(99)).is_err());
    }

    #[test]
    fn maker_identity_and_transfer_collisions_are_not_trades() {
        let diff = line(
            101,
            r#"{"oid":8,"coin":"SOL","side":"A","px":"11","raw_book_diff":{"update":{"origSz":"2","newSz":"1"}}}"#,
        );
        let decode = |fields: &str| {
            data(
                std::slice::from_ref(&diff),
                &[line(
                    101,
                    &format!(
                        r#"["u",{{"coin":"SOL","oid":8,"sz":"1","crossed":false,"tid":1{fields}}}]"#
                    ),
                )],
            )
        };
        for fields in [r#","px":"12""#, r#","side":"B""#] {
            let d = decode(fields);
            assert_eq!(d.report.fills, 0);
            assert!(check_fills(&d.report).is_err());
        }
        for dir in [
            "Net Child Vaults",
            "Auto-Deleveraging",
            "Liquidated Cross Long",
        ] {
            let d = decode(&format!(r#","dir":"{dir}""#));
            assert!(matches!(d.events[0].kind, EventKind::Resize { .. }));
            assert_eq!(d.report.fills_off_book, 1);
            assert_eq!(d.report.fills_unmatched, 0);
        }
        // A label never seen before must not hide a trade the book shows.
        let d = decode(r#","dir":"Some New Label""#);
        assert!(matches!(d.events[0].kind, EventKind::Fill { .. }));
        assert_eq!((d.report.fills, d.report.fills_off_book), (1, 0));
        for fields in ["", r#","px":"11.00","side":"A""#] {
            assert_eq!(decode(fields).report.fills, 1);
        }
    }

    /// A backstop liquidation and a netting between vaults are written as
    /// fills with a maker side, but no order rested and no diff follows
    /// (both stopped `serve` on mainnet, 2026-12-26). A book trade whose
    /// diff is missing is still refused, and so is a fill with no `dir`.
    #[test]
    fn fills_away_from_the_book_need_no_diff() {
        let fill = |dir: &str| {
            line(
                101,
                &format!(
                    r#"["u",{{"coin":"SOL","px":"9.0","sz":"1.0","side":"A","oid":8,"crossed":false,"tid":3{dir}}}],
                       ["v",{{"coin":"SOL","px":"9.0","sz":"1.0","side":"B","oid":8,"crossed":true,"tid":3{dir}}}]"#
                ),
            )
        };
        let counts = |dir: &str| {
            let r = data(&[line(101, "")], &[fill(dir)]).report;
            assert_eq!(check_fills(&r).is_ok(), r.fills_unmatched == 0);
            (r.fills_unmatched, r.fills_off_book)
        };
        assert_eq!(counts(r#","dir":"Liquidated Isolated Long""#), (0, 1));
        assert_eq!(counts(r#","dir":"Net Child Vaults""#), (0, 1));
        assert_eq!(counts(r#","dir":"Close Long""#), (1, 0));
        assert_eq!(counts(r#","dir":"Long > Short""#), (1, 0));
        assert_eq!(counts(r#","dir":null"#), (1, 0));
        assert_eq!(counts(""), (1, 0));
    }

    #[test]
    fn events_classes_and_checkpoint_equality() {
        let seed = read_checkpoint(CK.as_bytes(), "SOL", Scale::perp(2), Some(100)).unwrap();
        let diffs = [
            // ALO jumps the queue at 10.0; a cancel; a taker fills oid 4.
            line(
                101,
                r#"{"user":"u","oid":5,"coin":"SOL","side":"B","px":"10.0","raw_book_diff":{"new":{"sz":"1.5","insertBefore":2}}},
                   {"user":"u","oid":1,"coin":"SOL","side":"B","px":"10.0","raw_book_diff":"remove"},
                   {"user":"u","oid":9,"coin":"ETH","side":"B","px":"1.0","raw_book_diff":"remove"},
                   {"user":"u","oid":4,"coin":"SOL","side":"A","px":"11.0","raw_book_diff":{"update":{"origSz":"3.0","newSz":"0.0"}}},
                   {"user":"u","oid":4,"coin":"SOL","side":"A","px":"11.0","raw_book_diff":"remove"},
                   {"user":"u","oid":6,"coin":"SOL","side":"B","px":"11.0","raw_book_diff":{"new":{"sz":"1.0"}}}"#,
            ),
            line(102, ""),
        ];
        let fills = [
            line(
                101,
                r#"["u",{"coin":"SOL","px":"11.0","sz":"3.0","side":"B","time":1,"oid":6,"crossed":true,"tid":7,"twapId":null,"priorityGas":"0.5"}],
                   ["v",{"coin":"SOL","px":"11.0","sz":"3.0","side":"A","time":1,"oid":4,"crossed":false,"tid":7,"twapId":null}]"#,
            ),
            line(102, ""),
        ];
        let d = data(&diffs, &fills);
        let classes: Vec<_> = d.events.iter().map(|e| e.class).collect();
        assert_eq!(
            classes,
            [
                Class::Maker,
                Class::Cancel,
                Class::Taker,
                Class::Taker,
                Class::Taker
            ]
        );
        assert!(matches!(d.events[2].kind, EventKind::Fill { .. }));
        assert!(matches!(
            d.events[3].kind,
            EventKind::Remove {
                reason: RemoveReason::Fill
            }
        ));
        assert_eq!(d.report.fills, 1);
        assert_eq!(d.report.insert_before, 1);
        assert_eq!(d.report.priority_fills, 1);
        assert_eq!(
            d.paid_taker_blocks,
            [parse_time_ns("2026-12-16T00:00:41.5").unwrap()]
        );
        assert_eq!(d.blocks, Some((101, 102)));

        // The book after block 101: bids 11.0 [6], 10.0 [5, 2]; no asks.
        let after = read_checkpoint(
            r#"[["SOL",[[
              {"coin":"SOL","side":"B","limitPx":"11.0","sz":"1.0","oid":6,"isTrigger":false},
              {"coin":"SOL","side":"B","limitPx":"10.0","sz":"1.5","oid":5,"isTrigger":false},
              {"coin":"SOL","side":"B","limitPx":"10.0","sz":"2.0","oid":2,"isTrigger":false}],[]]]]"#
                .as_bytes(),
            "SOL",
            Scale::perp(2),
            Some(101),
        )
        .unwrap();
        let (r, rep) =
            verified_replay(&d, &[seed.clone(), after.clone()], ReplayConfig::default()).unwrap();
        assert_eq!(rep.checkpoints_checked, 1);
        assert_eq!(r.report().events, 5);

        // Queue order matters: the same orders in FIFO order are a mismatch.
        let mut fifo = after;
        fifo.bids.swap(1, 2);
        let err = verified_replay(&d, &[seed.clone(), fifo], ReplayConfig::default()).unwrap_err();
        assert_eq!(err.check, "checkpoint");

        // A seed at the wrong height is refused.
        let mut wrong = seed;
        wrong.height = 99;
        assert_eq!(
            verified_replay(&d, &[wrong], ReplayConfig::default())
                .unwrap_err()
                .check,
            "seed"
        );
    }

    /// The blocks a verified replay covers are counted from the events it
    /// keeps, and the fills check takes any counts: `NodeData` has public
    /// fields, so a caller can hand over events of their own with a report
    /// that was never filled in.
    #[test]
    fn a_report_that_was_never_filled_in_breaks_no_count() {
        let seed = read_checkpoint(CK.as_bytes(), "SOL", Scale::perp(2), Some(100)).unwrap();
        let cancel = |oid: u64| {
            format!(
                r#"{{"user":"u","oid":{oid},"coin":"SOL","side":"B","px":"10.0","raw_book_diff":"remove"}}"#
            )
        };
        let diffs = [line(101, &cancel(1)), line(102, &cancel(2))];
        let mut d = data(&diffs, &[line(101, ""), line(102, "")]);
        // The book after block 101; block 102 comes after the last checkpoint.
        let after = read_checkpoint(
            r#"[["SOL",[[
              {"coin":"SOL","side":"B","limitPx":"10.0","sz":"2.0","oid":2,"isTrigger":false}],[
              {"coin":"SOL","side":"A","limitPx":"11.0","sz":"3.0","oid":4,"isTrigger":false}]]]]"#
                .as_bytes(),
            "SOL",
            Scale::perp(2),
            Some(101),
        )
        .unwrap();
        let counts = |d: &NodeData| {
            let (r, rep) =
                verified_replay(d, &[seed.clone(), after.clone()], ReplayConfig::default())
                    .unwrap();
            (r.report().events, r.report().blocks, rep.blocks_unchecked)
        };
        assert_eq!(d.report.blocks_with_events, 2);
        assert_eq!(counts(&d), (1, 1, 1));
        d.report = NodeReport::default();
        assert_eq!(counts(&d), (1, 1, 1));

        let more_than_all = NodeReport {
            resizes_reduce_only: 1,
            ..NodeReport::default()
        };
        assert!(check_fills(&more_than_all).is_ok());
    }

    #[test]
    fn single_read_requires_a_coin() {
        let reader = NodeReader::many(&[]);
        let err = reader.read(&[][..], &[][..]).unwrap_err();
        assert!(err.to_string().contains("coin"), "{err}");
        assert!(reader.read_many(&[][..], &[][..]).unwrap().is_empty());
    }

    /// One pass over files with several coins gives each coin what reading
    /// it alone gives; coins not asked for are skipped.
    #[test]
    fn many_coins_in_one_pass() {
        let diffs = [
            line(
                101,
                r#"{"user":"u","oid":5,"coin":"SOL","side":"B","px":"10.0","raw_book_diff":{"new":{"sz":"1.5"}}},
                   {"user":"u","oid":9,"coin":"ETH","side":"A","px":"2000.0","raw_book_diff":{"new":{"sz":"0.25"}}},
                   {"user":"u","oid":7,"coin":"BTC","side":"A","px":"90000","raw_book_diff":{"new":{"sz":"0.001"}}}"#,
            ),
            line(
                102,
                r#"{"user":"u","oid":9,"coin":"ETH","side":"A","px":"2000.0","raw_book_diff":"remove"}"#,
            ),
        ];
        let (d, f) = (diffs.join("\n"), [line(101, ""), line(102, "")].join("\n"));
        let both = NodeReader::many(&[("ETH", Scale::perp(4)), ("SOL", Scale::perp(2))])
            .read_many(d.as_bytes(), f.as_bytes())
            .unwrap();
        assert_eq!(both.len(), 2);
        assert_eq!(
            (both[0].coin.as_str(), both[1].coin.as_str()),
            ("ETH", "SOL")
        );
        let sol = NodeReader::new("SOL", Scale::perp(2))
            .read(d.as_bytes(), f.as_bytes())
            .unwrap();
        assert_eq!(both[1].events, sol.events);
        assert_eq!(both[0].events.len(), 2);
        assert_eq!(
            (both[0].report.blocks, both[1].report.blocks_with_events),
            (2, 1)
        );
    }

    /// The live decoder keeps what the statuses said of an order only while
    /// the order is in the book. On the HIP-3 fixture, whose 42,658 statuses
    /// include IOC, market, trigger and rejected orders, it still reads
    /// every event as the batch reader does, which has all the statuses at
    /// hand from the start.
    #[test]
    fn a_live_decoder_forgets_the_orders_that_never_reach_the_book() {
        let lines = |kind: &str| -> Vec<String> {
            let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node_hip3");
            open(format!(
                "{dir}/xyzGOLD_1260580001_1260590000_node_{kind}.jsonl.gz"
            ))
            .unwrap()
            .lines()
            .map(Result::unwrap)
            .collect()
        };
        let (diffs, fills) = (lines("raw_book_diffs"), lines("fills"));
        let statuses = lines("order_statuses");
        let reader = NodeReader::new("xyz:GOLD", Scale::perp(4));
        let batch = reader
            .clone()
            .statuses(statuses.join("\n").as_bytes())
            .unwrap()
            .read(diffs.join("\n").as_bytes(), fills.join("\n").as_bytes())
            .unwrap();

        let mut live = LiveDecoder::new(&reader, true);
        let (mut events, mut block, mut takers) = (Vec::new(), Vec::new(), Vec::new());
        for ((d, f), s) in diffs.iter().zip(&fills).zip(&statuses) {
            live.statuses(s.as_bytes()).unwrap();
            live.block(d.as_bytes(), f.as_bytes()).unwrap();
            live.take(0, &mut block, &mut takers);
            events.append(&mut block);
        }
        assert_eq!(events, batch.events);
        let (r, b) = (live.report(0), &batch.report);
        assert_eq!(
            (
                r.adds_tif_guessed,
                r.removes_unexplained,
                r.resizes_reduce_only
            ),
            (
                b.adds_tif_guessed,
                b.removes_unexplained,
                b.resizes_reduce_only
            )
        );

        // What it still holds is of orders that are in the book.
        let mut resting = FxHashSet::default();
        for e in &events {
            match e.kind {
                EventKind::Add { .. } => resting.insert(e.oid),
                EventKind::Remove { .. } => resting.remove(&e.oid),
                _ => false,
            };
        }
        let c = &live.states[0].r;
        let held: FxHashSet<u64> = (c.tifs.keys().chain(c.cancels.keys()))
            .chain(c.scheduled.iter().chain(&c.reduce_only))
            .copied()
            .collect();
        let off_book = held.difference(&resting).count();
        assert_eq!(off_book, 0, "of {} orders held", held.len());
        assert!(live.states[0].noted.is_empty());
        assert!(!held.is_empty() && live.status_bytes() > 0);
    }

    #[test]
    fn parallel_decode_matches_serial_and_prioritizes_diff_errors() {
        let reader = NodeReader::new("SOL", Scale::perp(2));
        let mut serial = LiveDecoder::new(&reader, false);
        let mut parallel = LiveDecoder::new(&reader, false);
        parallel.parallel_threshold = Some(1);
        let d=br#"{"block_time":"2026-12-16T19:16:30.966113088","block_number":2,"events":[{"oid":1,"coin":"SOL","side":"B","px":"1","raw_book_diff":{"new":{"sz":"2"}}}]}"#;
        let f = br#"{"block_time":"2026-12-16T19:16:30.966113088","block_number":2,"events":[]}"#;
        assert_eq!(serial.block(d, f).unwrap(), parallel.block(d, f).unwrap());
        assert_eq!(serial.states[0].events, parallel.states[0].events);
        for (diff, fill) in [(d.as_slice(), b"!".as_slice()), (b"!", b"!")] {
            assert_eq!(
                serial.block(diff, fill).unwrap_err().to_string(),
                parallel.block(diff, fill).unwrap_err().to_string()
            );
        }
    }

    #[test]
    fn fill_worker_drains_errors_and_handles_disconnect() {
        let mut decoder = LiveDecoder::new(&NodeReader::new("SOL", Scale::perp(2)), false);
        decoder.set_parallel(Some(1));
        let good =
            br#"{"block_time":"2026-12-16T19:16:30.966113088","block_number":2,"events":[]}"#;
        assert!(decoder.block(b"!", b"!").is_err());
        assert!(decoder.worker.is_some());
        assert!(decoder.block(good, good).is_ok());
        assert!(decoder.block(good, b"!").is_err());
        assert!(decoder.block(good, good).is_ok());
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        drop(rx);
        decoder.worker.as_mut().unwrap().send = tx;
        assert!(decoder.block(good, good).is_ok());
        assert!(decoder.worker.is_none());
        assert!(decoder.block(good, good).is_ok());
        decoder.set_parallel(None);
        assert!(decoder.worker.is_none());
    }

    #[test]
    fn a_file_that_cannot_be_opened_is_named() {
        let Err(e) = open("no/such/dir/19.gz") else {
            panic!("opened a missing file");
        };
        let msg = e.to_string();
        assert!(msg.contains("19.gz"), "{msg}");
    }

    #[test]
    fn compact_wire_format_falls_back_on_any_deviation() {
        let s = r#"{"local_time":"x","block_time":"t","block_number":2,"events":[{"user":"u","oid":3,"coin":"SOL","side":"B","px":"1","raw_book_diff":{"new":{"sz":"2","insertBefore":4}}}]}"#;
        let d = compact_diffs(s).unwrap();
        assert_eq!(d.events[0].oid, 3);
        assert!(matches!(
            d.events[0].raw_book_diff,
            Payload::Parsed(DiffBody::New(NewBody {
                insert_before: Some(4),
                ..
            }))
        ));
        for bad in [
            s.replace(":3", ":03"),
            s.replace(":3", ":18446744073709551616"),
            s.replace("SOL", "S\nOL"),
            s.replace("}]", "},]"),
            format!("{s}x"),
        ] {
            assert!(compact_diffs(&bad).is_none());
            assert!(live_diffs(&bad).is_err());
        }
        let extra = s.replace("\"oid\"", "\"future\":true,\"oid\"");
        assert!(compact_diffs(&extra).is_none());
        assert_eq!(live_diffs(&extra).unwrap().events[0].oid, 3);
    }

    #[test]
    fn typed_diffs_and_status_tracking_keep_wire_semantics() {
        let d = r#"{"block_time":"t","block_number":1,"events":[{"oid":2,"coin":"SOL","side":"B","px":"1","raw_book_diff":{"new":{"sz":"1"}}}]}"#;
        assert!(matches!(
            live_diffs(d).unwrap().events[0].raw_book_diff,
            Payload::Parsed(DiffBody::New(_))
        ));
        let future = d.replace("new", "unsupported");
        assert!(matches!(
            live_diffs(&future).unwrap().events[0].raw_book_diff,
            Payload::Raw(_)
        ));
        let mut decoder = LiveDecoder::new(&NodeReader::new("SOL", Scale::perp(2)), true);
        let mut tracked = FxHashMap::default();
        tracked.insert("abc".to_owned(), None);
        decoder.statuses_tracking(br#"{"block_number":1,"block_time":"t","events":[{"status":"canceled","order":{"coin":"SOL","oid":2,"cloid":"ABC"}},["u",{"status":"open","order":{"coin":"ETH","oid":3,"cloid":"AbC"}}]]}"#,&mut tracked).unwrap();
        assert_eq!(tracked["abc"], Some(3));
    }

    #[test]
    fn missing_block_is_an_error() {
        let diffs = [line(101, ""), line(103, "")];
        let fills = [line(101, ""), line(102, ""), line(103, "")].join("\n");
        let r = NodeReader::new("SOL", Scale::perp(2))
            .read(diffs.join("\n").as_bytes(), fills.as_bytes());
        assert!(r.unwrap_err().to_string().contains("missing or repeated"));
    }
}
