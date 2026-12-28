//! `hyperghost manifest` (feature `tools`): one line per block of recorded
//! node output, with what each stream held and the book after the block, so
//! that two readers can find the first block where they differ.
//!
//! The format and the exact bytes hashed are in docs/manifest.md.
//! `scripts/block_manifest.py` writes the same file without this crate, and
//! `tests/block_manifest.rs` builds it from [`crate::node::NodeReader`].
//!
//! A manifest is not anonymous: the digest of a small block can be tested
//! against guessed contents.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};

use crate::book::Book;
use crate::check::content_hash;
use crate::event::Side;
use crate::node::{self, NodeError};
use crate::num::{Px, Scale};
use crate::snapshot::decimal;

mod compare;
pub use compare::{Comparison, compare};

const FORMAT: &str = "l4 block manifest";
const VERSION: u64 = 1;
const TAG: &str = "hlbm1";
/// More blocks than this in one file is a damaged block number or a slip in
/// `to`, not a recording: over two weeks at 70 ms a block.
const MAX_BLOCKS: u64 = 20_000_000;

/// Why a manifest could not be written or compared.
#[derive(Debug)]
pub enum ManifestError {
    /// A file could not be read or written.
    Io(io::Error),
    /// A checkpoint or stream file could not be opened or read.
    Node(NodeError),
    /// The input is damaged, contradicts itself or does not fit together.
    Refused(String),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "io: {e}"),
            Self::Node(e) => write!(f, "{e}"),
            Self::Refused(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ManifestError {}

impl From<io::Error> for ManifestError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<NodeError> for ManifestError {
    fn from(e: NodeError) -> Self {
        Self::Node(e)
    }
}

type Result<T> = std::result::Result<T, ManifestError>;

fn refuse<T>(msg: impl Into<String>) -> Result<T> {
    Err(ManifestError::Refused(msg.into()))
}

/// The block after `block`. The largest number has none, so it is refused: a
/// slip in a range or a damaged number, never a block.
fn after(block: u64) -> Result<u64> {
    match block.checked_add(1) {
        Some(next) => Ok(next),
        None => refuse(format!(
            "block {block}: a wrong range or a damaged block number"
        )),
    }
}

/// What to read for [`write()`] and [`show`].
#[derive(Clone, Debug)]
pub struct Inputs {
    /// The coin, as the files name it.
    pub coin: String,
    /// Its decimals.
    pub scale: Scale,
    /// Raw book diff files in block order; none leaves the stream out.
    pub diffs: Vec<PathBuf>,
    /// Fill files in block order; none leaves the stream out.
    pub fills: Vec<PathBuf>,
    /// Order status files in block order; none leaves the stream out.
    pub statuses: Vec<PathBuf>,
    /// L4 checkpoints by height. One starts the book where it is unknown and
    /// must equal it where it is known.
    pub checkpoints: BTreeMap<u64, PathBuf>,
    /// First block; by default the one after the first checkpoint, or the
    /// first in the files.
    pub from: Option<u64>,
    /// Last block; by default the last in the files.
    pub to: Option<u64>,
}

/// What [`write()`] wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// First block.
    pub from: u64,
    /// Last block.
    pub to: u64,
    /// Blocks after which the book is known.
    pub book_known: u64,
    /// The first of those.
    pub book_from: Option<u64>,
    /// Checkpoints the rebuilt book equaled.
    pub checked: Vec<u64>,
    /// Events of the coin in the range. Zero suggests a misspelled coin.
    pub events: u64,
}

// --- the bytes that are hashed ---------------------------------------------

/// The first 16 bytes of SHA-256, big-endian.
fn digest(text: &str) -> u128 {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(16)
        .fold(0, |n, &b| n << 8 | u128::from(b))
}

/// A decimal without leading or trailing zeros. A node prints a few large
/// sizes with float noise (`1701208.8999999999`), so a number of more than
/// 15 significant digits, the most a double always holds, is rounded to 15.
fn canonical(s: &str) -> std::result::Result<String, String> {
    let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    let (whole, frac) = s.split_once('.').unwrap_or((s, "0"));
    if whole.is_empty() || frac.is_empty() || !digits(whole) || !digits(frac) {
        return Err(format!("not a plain decimal string: {s:?}"));
    }
    // One leading zero, so that rounding up always has a digit to carry to.
    let mut d = format!("0{whole}{frac}").into_bytes();
    let keep = d.iter().take_while(|&&b| b == b'0').count() + 15;
    if let Some(&next) = d.get(keep) {
        d[keep..].fill(b'0');
        if next >= b'5' {
            for b in d[..keep].iter_mut().rev() {
                if *b != b'9' {
                    *b += 1;
                    break;
                }
                *b = b'0';
            }
        }
    }
    let text: String = d.into_iter().map(char::from).collect();
    let (whole, frac) = text.split_at(1 + whole.len());
    let (whole, frac) = (whole.trim_start_matches('0'), frac.trim_end_matches('0'));
    let whole = if whole.is_empty() { "0" } else { whole };
    Ok(if frac.is_empty() {
        whole.to_owned()
    } else {
        format!("{whole}.{frac}")
    })
}

/// A word that cannot be mistaken for the separators around it.
fn word(s: &str) -> std::result::Result<&str, String> {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic()) {
        Ok(s)
    } else {
        Err(format!("not a word of printable ASCII: {s:?}"))
    }
}

fn side_of(s: &str) -> std::result::Result<Side, String> {
    match s {
        "B" => Ok(Side::Bid),
        "A" => Ok(Side::Ask),
        _ => Err(format!("side {s:?}")),
    }
}

fn side_letter(s: Side) -> &'static str {
    match s {
        Side::Bid => "B",
        Side::Ask => "A",
    }
}

/// The three streams, in the order the file lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stream {
    Diffs,
    Fills,
    Statuses,
}

impl Stream {
    const ALL: [Self; 3] = [Self::Diffs, Self::Fills, Self::Statuses];

    fn name(self) -> &'static str {
        match self {
            Self::Diffs => "diffs",
            Self::Fills => "fills",
            Self::Statuses => "statuses",
        }
    }
}

#[derive(Deserialize)]
struct Line<'a> {
    #[serde(borrow)]
    block_time: Cow<'a, str>,
    block_number: u64,
    #[serde(borrow)]
    events: &'a RawValue,
}

/// One book diff of the coin.
#[derive(Deserialize)]
struct Diff<'a> {
    oid: u64,
    #[serde(borrow)]
    side: Cow<'a, str>,
    #[serde(borrow)]
    px: Cow<'a, str>,
    #[serde(borrow)]
    #[serde(rename = "raw_book_diff")]
    change: Change<'a>,
}

#[derive(Deserialize)]
enum Change<'a> {
    #[serde(rename = "new")]
    New {
        #[serde(borrow)]
        sz: Cow<'a, str>,
        #[serde(rename = "insertBefore", default)]
        insert_before: Option<u64>,
    },
    #[serde(rename = "update")]
    Update {
        #[serde(rename = "origSz", borrow)]
        orig_sz: Cow<'a, str>,
        #[serde(rename = "newSz", borrow)]
        new_sz: Cow<'a, str>,
    },
    #[serde(rename = "remove")]
    Remove,
}

#[derive(Deserialize)]
struct Fill<'a> {
    oid: u64,
    #[serde(borrow)]
    side: Cow<'a, str>,
    #[serde(borrow)]
    px: Cow<'a, str>,
    #[serde(borrow)]
    sz: Cow<'a, str>,
    crossed: bool,
    tid: u64,
}

#[derive(Deserialize)]
struct Status<'a> {
    #[serde(borrow)]
    status: Cow<'a, str>,
    #[serde(borrow)]
    order: StatusOrder<'a>,
}

#[derive(Deserialize)]
struct StatusOrder<'a> {
    oid: u64,
    #[serde(borrow)]
    side: Cow<'a, str>,
    #[serde(rename = "limitPx", borrow)]
    limit_px: Cow<'a, str>,
    #[serde(borrow)]
    sz: Cow<'a, str>,
    #[serde(default, borrow)]
    tif: Option<Cow<'a, str>>,
    #[serde(rename = "reduceOnly", default)]
    reduce_only: bool,
}

#[derive(Deserialize)]
struct CoinOnly<'a> {
    #[serde(borrow)]
    coin: Cow<'a, str>,
}

#[derive(Deserialize)]
struct OrderOnly<'a> {
    #[serde(borrow)]
    order: CoinOnly<'a>,
}

type Parsed<T> = std::result::Result<T, String>;

fn json<'a, T: Deserialize<'a>>(text: &'a str) -> Parsed<T> {
    serde_json::from_str(text).map_err(|e| e.to_string())
}

/// The object of an event that may come as `[user, object]`.
fn body(event: &RawValue) -> Parsed<&str> {
    let text = event.get();
    if text.starts_with('[') {
        let (_, inner): (IgnoredAny, &RawValue) = json(text)?;
        Ok(inner.get())
    } else {
        Ok(text)
    }
}

/// The coin's events in one block of a stream: how many, and the text that
/// is hashed. `each` sees every diff.
fn events_text(
    stream: Stream,
    coin: &str,
    block: u64,
    events: &str,
    mut each: impl FnMut(&Diff) -> Parsed<()>,
) -> Parsed<(u64, String)> {
    let mut text = format!("{TAG} {} {coin} {block}\n", stream.name());
    let mut n = 0;
    for event in json::<Vec<&RawValue>>(events)? {
        let e = body(event)?;
        let its = match stream {
            Stream::Statuses => json::<OrderOnly>(e)?.order.coin,
            Stream::Diffs | Stream::Fills => json::<CoinOnly>(e)?.coin,
        };
        if its != coin {
            continue;
        }
        n += 1;
        match stream {
            Stream::Diffs => {
                let d: Diff = json(e)?;
                push_diff(&mut text, &d)?;
                each(&d)?;
            }
            Stream::Fills => push_fill(&mut text, &json(e)?)?,
            Stream::Statuses => push_status(&mut text, &json(e)?)?,
        }
    }
    Ok((n, text))
}

fn push_diff(out: &mut String, d: &Diff) -> Parsed<()> {
    let at = format!(
        "{} {} {}",
        d.oid,
        side_letter(side_of(&d.side)?),
        canonical(&d.px)?
    );
    match &d.change {
        Change::New { sz, insert_before } => {
            let _ = write!(out, "new {at} {} ", canonical(sz)?);
            let _ = match insert_before {
                Some(o) => writeln!(out, "{o}"),
                None => writeln!(out, "-"),
            };
        }
        Change::Update { orig_sz, new_sz } => {
            let (a, b) = (canonical(orig_sz)?, canonical(new_sz)?);
            let _ = writeln!(out, "update {at} {a} {b}");
        }
        Change::Remove => {
            let _ = writeln!(out, "remove {at}");
        }
    }
    Ok(())
}

fn push_fill(out: &mut String, f: &Fill) -> Parsed<()> {
    let _ = writeln!(
        out,
        "fill {} {} {} {} {} {}",
        f.oid,
        side_letter(side_of(&f.side)?),
        canonical(&f.px)?,
        canonical(&f.sz)?,
        if f.crossed { "taker" } else { "maker" },
        f.tid
    );
    Ok(())
}

fn push_status(out: &mut String, s: &Status) -> Parsed<()> {
    let o = &s.order;
    let _ = writeln!(
        out,
        "status {} {} {} {} {} {} {}",
        o.oid,
        side_letter(side_of(&o.side)?),
        canonical(&o.limit_px)?,
        canonical(&o.sz)?,
        word(&s.status)?,
        o.tif.as_deref().map_or(Ok("-"), word)?,
        if o.reduce_only { "reduce" } else { "-" }
    );
    Ok(())
}

// --- the book ---------------------------------------------------------------

/// A price level: bid or ask, and the price.
type LevelKey = (bool, i64);

/// The replay's own [`Book`], and the running sum of its level digests.
struct Digested<'a> {
    coin: &'a str,
    scale: Scale,
    book: Book,
    levels: FxHashMap<LevelKey, u128>,
    sum: u128,
    changed: BTreeSet<LevelKey>,
}

impl<'a> Digested<'a> {
    fn new(coin: &'a str, scale: Scale, book: Book) -> Self {
        let mut b = Self {
            coin,
            scale,
            book,
            levels: FxHashMap::default(),
            sum: 0,
            changed: BTreeSet::new(),
        };
        b.changed = b.every_level();
        b
    }

    fn every_level(&self) -> BTreeSet<LevelKey> {
        [Side::Bid, Side::Ask]
            .into_iter()
            .flat_map(|s| {
                self.book
                    .levels_best_first(s)
                    .map(move |(px, _)| (s == Side::Bid, px.0))
            })
            .collect()
    }

    fn apply(&mut self, d: &Diff) -> Parsed<()> {
        let side = side_of(&d.side)?;
        let px = self.scale.parse_px(&d.px).map_err(|e| e.to_string())?;
        let sz = |s: &str| self.scale.parse_sz(s).map_err(|e| e.to_string());
        if !matches!(d.change, Change::New { .. })
            && self.book.order(d.oid).map(|(s, p, _)| (s, p)) != Some((side, px))
        {
            return Err(format!(
                "order {} is not on the book at {} {}",
                d.oid,
                side_letter(side),
                d.px
            ));
        }
        match &d.change {
            Change::New {
                sz: s,
                insert_before,
            } => self.book.add(d.oid, side, px, sz(s)?, *insert_before),
            Change::Update { orig_sz, new_sz } => self.book.fill(d.oid, sz(orig_sz)?, sz(new_sz)?),
            Change::Remove => self.book.remove(d.oid).map(drop),
        }
        .map_err(|e| e.to_string())?;
        self.changed.insert((side == Side::Bid, px.0));
        Ok(())
    }

    /// The text hashed for one level; `None` if no order rests there.
    fn level_text(&self, (bid, px): LevelKey) -> Option<String> {
        let side = if bid { Side::Bid } else { Side::Ask };
        let orders = self.book.level_orders(side, Px(px));
        if orders.is_empty() {
            return None;
        }
        // Written as the events write them, so rounded to 15 digits too. A
        // number under 10^15 units has no more digits than that.
        let number = |units: i128, decimals| {
            let exact = decimal(units, decimals);
            if units < 10_i128.pow(15) {
                return exact;
            }
            canonical(&exact).unwrap_or(exact)
        };
        let mut t = format!(
            "{TAG} level {} {} {}\n",
            self.coin,
            side_letter(side),
            number(i128::from(px), self.scale.px_decimals)
        );
        for (oid, sz) in orders {
            let sz = number(i128::from(sz.0), self.scale.sz_decimals);
            let _ = writeln!(t, "{oid} {sz}");
        }
        Some(t)
    }

    /// `"orders":..,"levels":..,"digest":..` now; hashes only what changed.
    fn record(&mut self) -> String {
        for key in std::mem::take(&mut self.changed) {
            let new = self.level_text(key).map(|t| digest(&t));
            let old = match new {
                Some(d) => self.levels.insert(key, d),
                None => self.levels.remove(&key),
            };
            self.sum = self
                .sum
                .wrapping_sub(old.unwrap_or(0))
                .wrapping_add(new.unwrap_or(0));
        }
        format!(
            r#""orders":{},"levels":{},"digest":"{:032x}""#,
            self.book.len(),
            self.levels.len(),
            self.sum
        )
    }

    /// The text hashed for these levels, best price first, bids first.
    fn text(&self, keys: &BTreeSet<LevelKey>) -> String {
        let bids = keys.iter().rev().filter(|k| k.0);
        let asks = keys.iter().filter(|k| !k.0);
        bids.chain(asks)
            .filter_map(|&k| self.level_text(k))
            .collect()
    }
}

// --- reading ----------------------------------------------------------------

/// Whether a line that does not parse is one the node is still writing: the
/// last line of a plain file, with no newline after it. Such a line is
/// skipped, the rule of `hyperghost check` and the replay. A line with its
/// newline was written whole, and a `.gz` or `.zst` file is finished before
/// it is compressed, so there a line that does not parse is damage.
fn cut_off(path: &Path, line: &[u8]) -> bool {
    let packed = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gz") || e.eq_ignore_ascii_case("zst"));
    !packed && line.last() != Some(&b'\n')
}

/// Call `each` with every line of the files, in order, naming the file and
/// line in its error.
fn for_each_line(files: &[PathBuf], mut each: impl FnMut(&Line) -> Result<()>) -> Result<()> {
    let mut buf = Vec::new();
    for path in files {
        let mut r = node::open(path)?;
        for n in 1_u64.. {
            let at =
                |m: String| ManifestError::Refused(format!("{} line {n}: {m}", path.display()));
            buf.clear();
            if r.read_until(b'\n', &mut buf)
                .map_err(|e| node::io_at(path, e))?
                == 0
            {
                break;
            }
            if buf.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let line: Line = match serde_json::from_slice(&buf) {
                Ok(line) => line,
                Err(_) if cut_off(path, &buf) => break,
                Err(e) => return Err(at(e.to_string())),
            };
            each(&line).map_err(|e| match e {
                ManifestError::Refused(m) => at(m),
                e => e,
            })?;
        }
    }
    Ok(())
}

/// Remembers a hash of every block, to tell a repeat from a contradiction.
/// A restarted node writes blocks again; equal copies are one block.
#[derive(Default)]
struct Copies(FxHashMap<u64, u64>);

impl Copies {
    /// True if this block is new.
    fn first(&mut self, line: &Line) -> Result<bool> {
        let block = line.block_number;
        let hash = content_hash(line.block_time.as_bytes(), line.events.get().as_bytes());
        match self.0.insert(block, hash) {
            None => Ok(true),
            Some(old) if old == hash => Ok(false),
            Some(_) => refuse(format!("two different copies of block {block}")),
        }
    }
}

/// A block's events for [`show`]: how many, and the text hashed.
type Shown = (u64, String);

/// What a stream holds for one block.
struct Held {
    time_ns: u64,
    events: u64,
    digest: u128,
}

impl Held {
    fn json(held: Option<&Self>) -> String {
        held.map_or("null".to_owned(), |h| {
            format!(r#"{{"events":{},"digest":"{:032x}"}}"#, h.events, h.digest)
        })
    }
}

fn time_of(line: &Line) -> Result<u64> {
    node::parse_time_ns(&line.block_time).map_err(ManifestError::Refused)
}

/// Every wanted block of a stream that does not move the book, and the text
/// hashed for `keep`.
fn scan(
    files: &[PathBuf],
    stream: Stream,
    coin: &str,
    want: impl Fn(u64) -> bool,
    keep: Option<u64>,
) -> Result<(BTreeMap<u64, Held>, Option<Shown>)> {
    let (mut out, mut kept) = (BTreeMap::new(), None);
    let mut copies = Copies::default();
    for_each_line(files, |line| {
        let block = line.block_number;
        if !want(block) || !copies.first(line)? {
            return Ok(());
        }
        let (events, text) = events_text(stream, coin, block, line.events.get(), |_| Ok(()))
            .map_err(ManifestError::Refused)?;
        let held = Held {
            time_ns: time_of(line)?,
            events,
            digest: digest(&text),
        };
        out.insert(block, held);
        if keep == Some(block) {
            kept = Some((events, text));
        }
        Ok(())
    })?;
    Ok((out, kept))
}

// --- writing ----------------------------------------------------------------

/// Builds the file block by block. Memory grows with the number of blocks,
/// not of events.
struct Builder<'a> {
    inp: &'a Inputs,
    fills: BTreeMap<u64, Held>,
    statuses: BTreeMap<u64, Held>,
    first: u64,
    next: u64,
    book: Option<Digested<'a>>,
    start: Option<String>,
    seeded: Vec<u64>,
    lines: String,
    summary: Summary,
    /// For [`show`]: the block, whether to give every level, and the text.
    show: Option<(u64, bool)>,
    shown: String,
}

impl<'a> Builder<'a> {
    fn new(
        inp: &'a Inputs,
        first: u64,
        fills: BTreeMap<u64, Held>,
        statuses: BTreeMap<u64, Held>,
        show: Option<(u64, bool)>,
    ) -> Result<Self> {
        let mut b = Self {
            inp,
            fills,
            statuses,
            first,
            next: first,
            book: None,
            start: None,
            seeded: Vec::new(),
            lines: String::new(),
            summary: Summary::default(),
            show,
            shown: String::new(),
        };
        if let Some(before) = first.checked_sub(1) {
            if let Some(mut book) = b.checkpoint(before)? {
                b.start = Some(format!(r#"{{"block":{before},{}}}"#, book.record()));
                b.seeded.push(before);
                b.book = Some(book);
            }
        }
        Ok(b)
    }

    /// The book of the checkpoint at `height`, if there is one.
    fn checkpoint(&self, height: u64) -> Result<Option<Digested<'a>>> {
        let inp = self.inp;
        let Some(path) = inp.checkpoints.get(&height) else {
            return Ok(None);
        };
        let at = |m: String| ManifestError::Refused(format!("{}: {m}", path.display()));
        let book = node::read_checkpoint_file(path, &inp.coin, inp.scale, Some(height))
            .map_err(|e| at(e.to_string()))?
            .book(0, 0)
            .map_err(at)?;
        Ok(Some(Digested::new(&inp.coin, inp.scale, book)))
    }

    /// Blocks up to `block` that the diffs skip.
    fn skip_to(&mut self, block: u64) -> Result<()> {
        if block.saturating_sub(self.first) > MAX_BLOCKS {
            return refuse(format!(
                "block {block} is over {MAX_BLOCKS} blocks after the first, {}: \
                 a wrong range or a damaged block number",
                self.first
            ));
        }
        while self.next < block {
            // No line in the diffs: the book is unknown from here to the
            // next checkpoint.
            self.book = None;
            self.finish(None)?;
        }
        Ok(())
    }

    /// Take one line of the diffs, whose block is `self.next`.
    fn diffs(&mut self, line: &Line) -> Result<()> {
        let block = line.block_number;
        let book = &mut self.book;
        let (events, text) = events_text(
            Stream::Diffs,
            &self.inp.coin,
            block,
            line.events.get(),
            |d| book.as_mut().map_or(Ok(()), |b| b.apply(d)),
        )
        .map_err(|e| ManifestError::Refused(format!("block {block}: {e}")))?;
        let held = Held {
            time_ns: time_of(line)?,
            events,
            digest: digest(&text),
        };
        if self.show.is_some_and(|(b, _)| b == block) {
            push_shown(&mut self.shown, Stream::Diffs, Some(&(events, text)));
        }
        self.finish(Some(&held))
    }

    /// Check or start the book at a checkpoint, and write the block's line.
    fn finish(&mut self, diffs: Option<&Held>) -> Result<()> {
        let block = self.next;
        let touched = self.book.as_ref().map(|b| b.changed.clone());
        if let Some(truth) = self.checkpoint(block)? {
            if let Some(b) = &self.book {
                if let Some(d) = b.book.snapshot().diff(&truth.book.snapshot()) {
                    return refuse(format!(
                        "the book after block {block} differs from its checkpoint: {d}"
                    ));
                }
                self.summary.checked.push(block);
            } else {
                self.book = Some(truth);
                self.seeded.push(block);
            }
        }
        let (fills, statuses) = (self.fills.get(&block), self.statuses.get(&block));
        let held = [diffs, fills, statuses];
        let time = held.iter().flatten().next().map(|h| h.time_ns);
        if held.iter().flatten().any(|h| Some(h.time_ns) != time) {
            return refuse(format!(
                "block {block}: the streams give different block times"
            ));
        }
        let _ = write!(self.lines, r#"{{"block":{block},"time_ns":"#);
        let _ = match time {
            Some(t) => write!(self.lines, r#""{t}""#),
            None => write!(self.lines, "null"),
        };
        for (s, held) in Stream::ALL.into_iter().zip(held) {
            if !self.inp.files(s).is_empty() {
                let _ = write!(self.lines, r#","{}":{}"#, s.name(), Held::json(held));
            }
            self.summary.events += held.map_or(0, |h| h.events);
        }
        if let Some(b) = &mut self.book {
            let _ = writeln!(self.lines, r#","book":{{{}}}}}"#, b.record());
            self.summary.book_known += 1;
            self.summary.book_from.get_or_insert(block);
        } else {
            let _ = writeln!(self.lines, r#","book":null}}"#);
        }
        if let Some((_, whole)) = self.show.filter(|(b, _)| *b == block) {
            self.show_book(whole, touched.unwrap_or_default());
        }
        self.next = after(block)?;
        Ok(())
    }

    fn show_book(&mut self, whole: bool, touched: BTreeSet<LevelKey>) {
        if let Some(b) = &self.book {
            let (what, keys) = if whole {
                ("every level", b.every_level())
            } else {
                ("levels this block changed", touched)
            };
            let _ = write!(self.shown, "# book: {what}\n{}", b.text(&keys));
        } else {
            self.shown.push_str("# book: unknown\n");
        }
    }

    fn header(&self) -> String {
        let list = |v: &[u64]| v.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
        let streams: Vec<String> = Stream::ALL
            .into_iter()
            .filter(|&s| !self.inp.files(s).is_empty())
            .map(|s| format!("{:?}", s.name()))
            .collect();
        format!(
            concat!(
                r#"{{"format":"{}","version":{},"coin":{},"from":{},"to":{},"streams":[{}],"#,
                r#""start":{},"seeded":[{}],"checked":[{}]}}"#,
                "\n"
            ),
            FORMAT,
            VERSION,
            serde_json::Value::from(self.inp.coin.as_str()),
            self.first,
            self.next - 1,
            streams.join(","),
            self.start.as_deref().unwrap_or("null"),
            list(&self.seeded),
            list(&self.summary.checked),
        )
    }
}

fn push_shown(out: &mut String, s: Stream, held: Option<&Shown>) {
    let _ = match held {
        Some((n, text)) => write!(out, "# {}: {n} events\n{text}", s.name()),
        None => writeln!(out, "# {}: missing", s.name()),
    };
}

impl Inputs {
    fn files(&self, s: Stream) -> &[PathBuf] {
        match s {
            Stream::Diffs => &self.diffs,
            Stream::Fills => &self.fills,
            Stream::Statuses => &self.statuses,
        }
    }

    /// Read everything once and build every line.
    fn build(&self, show: Option<(u64, bool)>) -> Result<Builder<'_>> {
        word(&self.coin).map_err(ManifestError::Refused)?;
        if Stream::ALL.iter().all(|&s| self.files(s).is_empty()) {
            return refuse("no stream given");
        }
        let given = match (self.from, self.checkpoints.keys().next()) {
            (None, Some(&h)) => Some(after(h)?),
            (from, _) => from,
        };
        let want = |b: u64| given.is_none_or(|f| b >= f) && self.to.is_none_or(|t| b <= t);
        let keep = show.map(|(b, _)| b);
        let (fills, shown_fills) = scan(&self.fills, Stream::Fills, &self.coin, want, keep)?;
        let (statuses, shown_statuses) =
            scan(&self.statuses, Stream::Statuses, &self.coin, want, keep)?;
        let others = |f: fn(&BTreeMap<u64, Held>) -> Option<u64>| [f(&fills), f(&statuses)];
        let low = others(|m| m.keys().next().copied())
            .into_iter()
            .flatten()
            .min();
        let high = others(|m| m.keys().next_back().copied())
            .into_iter()
            .flatten()
            .max();

        let first = match given {
            Some(f) => f,
            None => match first_block(&self.diffs)?.into_iter().chain(low).min() {
                Some(b) => b,
                None => return refuse("the files hold no block"),
            },
        };
        let mut b = Builder::new(self, first, fills, statuses, show)?;
        let mut copies = Copies::default();
        for_each_line(&self.diffs, |line| {
            let block = line.block_number;
            if !want(block) || !copies.first(line)? {
                return Ok(());
            }
            if block < b.next {
                return refuse(format!(
                    "block {block} comes after block {}: give the files in block order",
                    b.next - 1
                ));
            }
            b.skip_to(block)?;
            b.diffs(line)
        })?;
        let Some(last) = self.to.or_else(|| high.max(b.next.checked_sub(1))) else {
            return refuse("the files hold no block");
        };
        if last < first {
            return refuse(format!("no block from {first} to {last}"));
        }
        b.skip_to(after(last)?)?;
        b.summary.from = first;
        b.summary.to = last;
        if keep.is_some() {
            // `shown` has the diffs, if there are any, and then the book.
            let book = b.shown.find("# book: ").unwrap_or(0);
            let tail = b.shown.split_off(book);
            if b.shown.is_empty() && !self.diffs.is_empty() {
                push_shown(&mut b.shown, Stream::Diffs, None);
            }
            for (s, held) in [
                (Stream::Fills, shown_fills),
                (Stream::Statuses, shown_statuses),
            ] {
                if !self.files(s).is_empty() {
                    push_shown(&mut b.shown, s, held.as_ref());
                }
            }
            b.shown.push_str(&tail);
        }
        Ok(b)
    }
}

/// The block of the first line.
fn first_block(files: &[PathBuf]) -> Result<Option<u64>> {
    #[derive(Deserialize)]
    struct Head {
        block_number: u64,
    }
    let mut line = Vec::new();
    for path in files {
        let mut r = node::open(path)?;
        loop {
            line.clear();
            if r.read_until(b'\n', &mut line)
                .map_err(|e| node::io_at(path, e))?
                == 0
            {
                break;
            }
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            match serde_json::from_slice::<Head>(&line) {
                Ok(h) => return Ok(Some(h.block_number)),
                // It holds no block yet, as an empty file holds none.
                Err(_) if cut_off(path, &line) => break,
                Err(e) => return refuse(format!("{}: {e}", path.display())),
            }
        }
    }
    Ok(None)
}

/// Why a manifest is not written under this name, if it is not. [`write()`]
/// makes plain text, or gzip for `.gz` in any letter case, and a reader
/// picks its decoder by the exact ending: [`compare`] could not read back a
/// `.zst`, a `.lz4` or a `.GZ`.
pub(crate) fn refused_name(out: &Path) -> Option<String> {
    let name = out.to_string_lossy();
    let packed = out
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gz"));
    let other = name.ends_with(".zst") || name.ends_with(".lz4");
    (other || packed != name.ends_with(".gz"))
        .then(|| format!("{name}: a manifest is plain text or gzip: name it .jsonl or .jsonl.gz"))
}

/// Write the manifest of `inputs` to `out`: whole, or not at all. A name
/// ending in `.gz` is compressed.
///
/// # Errors
///
/// [`ManifestError`] when a file cannot be read or written, a line does not
/// parse, a block has two different copies, the streams disagree on a block's
/// time, a diff does not fit the book, or the book differs from a checkpoint.
/// Also when `out` ends in `.zst` or `.lz4`, or in `.gz` in another letter
/// case, since [`compare`] could not read that file back.
pub fn write(inputs: &Inputs, out: &Path) -> Result<Summary> {
    if let Some(why) = refused_name(out) {
        return refuse(why);
    }
    let built = inputs.build(None)?;
    let dir = match out.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let name = out
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!("{name}.{}.tmp", std::process::id()));
    let header = built.header();
    let save = || -> io::Result<()> {
        let mut f = std::fs::File::create_new(&tmp)?;
        let parts = [&header, &built.lines];
        if out
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("gz"))
        {
            let mut z = flate2::write::GzEncoder::new(f, flate2::Compression::best());
            for p in &parts {
                z.write_all(p.as_bytes())?;
            }
            z.finish()?;
        } else {
            for p in &parts {
                f.write_all(p.as_bytes())?;
            }
        }
        std::fs::rename(&tmp, out)
    };
    if let Err(e) = save() {
        // Only what this call made: create_new failed if it was there before.
        if e.kind() != io::ErrorKind::AlreadyExists {
            let _ = std::fs::remove_file(&tmp);
        }
        return Err(node::io_at(out, e).into());
    }
    Ok(built.summary)
}

/// The text hashed for one block, to `diff` against another reader's: its
/// events, and the levels it changed or, with `whole_book`, every level.
/// It is the data itself.
///
/// # Errors
///
/// As [`write()`], and if `block` is before the first block.
pub fn show(inputs: &Inputs, block: u64, whole_book: bool) -> Result<String> {
    // The last checkpoint before the block is enough to know the book. With
    // none, the book is unknown before the block, so the block alone is
    // enough: what `write` has for it when it starts there.
    let from = inputs.checkpoints.range(..block).next_back();
    let inputs = Inputs {
        from: from.map(|(h, _)| h + 1).or(inputs.from).or(Some(block)),
        to: Some(block),
        ..inputs.clone()
    };
    let shown = inputs.build(Some((block, whole_book)))?.shown;
    Ok(shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_decimals() {
        for (s, want) in [
            ("3675.0", "3675"),
            ("0.70", "0.7"),
            ("0.0", "0"),
            ("007", "7"),
            ("100", "100"),
            ("0.000123", "0.000123"),
            // Float noise, both ways, and a carry into a new digit.
            ("1701208.8999999999", "1701208.9"),
            ("3.9999999999999996", "4"),
            ("999999999.99999999", "1000000000"),
            ("0.30000000000000004", "0.3"),
            ("123456789012345.5", "123456789012346"),
            ("123456789012345", "123456789012345"),
        ] {
            assert_eq!(canonical(s).unwrap(), want, "{s}");
        }
        for bad in ["", ".5", "5.", "-1", "1e3", "1.2.3", " 1", "+1"] {
            assert!(canonical(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn digest_is_the_start_of_sha256() {
        // printf 'hlbm1 diffs TEST 102\nupdate 12 A 100 3 2.25\n' | sha256sum
        let d = digest("hlbm1 diffs TEST 102\nupdate 12 A 100 3 2.25\n");
        assert_eq!(format!("{d:032x}"), "703e4df9cdcf380bbeed054cf6ad6bba");
    }
}
