//! Comparing two manifests down to the first block where they differ.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::BufRead;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::value::RawValue;

use super::{FORMAT, ManifestError, Result, Stream, VERSION, refuse};
use crate::node;

/// What [`compare`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    /// True if anything that was compared differs.
    pub differs: bool,
    /// The first block that differs.
    pub first: Option<u64>,
    /// The report: the first difference, the first block for each part, and
    /// everything that was not compared.
    pub text: String,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Events {
    events: u64,
    digest: String,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct BookNow {
    orders: u64,
    levels: u64,
    digest: String,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Start {
    block: u64,
    orders: u64,
    levels: u64,
    digest: String,
}

#[derive(Debug, Deserialize)]
struct Header {
    coin: String,
    from: u64,
    to: u64,
    streams: Vec<String>,
    start: Option<Start>,
}

/// One block line; `streams` in the order of the header's list.
struct Block {
    time_ns: Option<String>,
    streams: Vec<Option<Events>>,
    book: Option<BookNow>,
}

/// A manifest read line by line, refused if it is cut short or malformed.
struct Reader {
    path: PathBuf,
    header: Header,
    lines: std::io::Lines<Box<dyn BufRead>>,
    next: u64,
}

impl Reader {
    fn open(path: &Path) -> Result<Self> {
        let bad = |m: &str| ManifestError::Refused(format!("{}: {m}", path.display()));
        let mut lines = node::open(path)?.lines();
        let head = lines
            .next()
            .ok_or_else(|| bad("not a block manifest: it is empty"))?
            .map_err(|e| node::io_at(path, e))?;
        // A Value would silently keep only the last copy of a repeated key.
        // Check the keys, then the version, so that a manifest of a later
        // version is named as one even if its header has other fields.
        let Fields(mut keys) =
            serde_json::from_str(&head).map_err(|e| bad(&format!("not a block manifest: {e}")))?;
        if field::<String>(&mut keys, "format").ok().as_deref() != Some(FORMAT) {
            return Err(bad("not a block manifest"));
        }
        let version = keys.get("version").map_or("none", |v| v.get());
        if version != VERSION.to_string() {
            return Err(bad(&format!("version {version}, not {VERSION}")));
        }
        let header: Header =
            serde_json::from_str(&head).map_err(|e| bad(&format!("header: {e}")))?;
        let known = Stream::ALL.map(Stream::name);
        let places = header
            .streams
            .iter()
            .map(|s| known.iter().position(|k| k == s));
        if !places.clone().all(|p| p.is_some()) || !places.is_sorted_by(|a, b| a < b) {
            return Err(bad(&format!("streams {:?}", header.streams)));
        }
        if header.from > header.to {
            return Err(bad("it covers no block"));
        }
        // The block after the last must have a number, to read up to it.
        if header.to == u64::MAX {
            return Err(bad(&format!(
                "header: to {}: a damaged block number",
                header.to
            )));
        }
        Ok(Self {
            path: path.to_owned(),
            next: header.from,
            header,
            lines,
        })
    }

    fn bad(&self, m: &str) -> ManifestError {
        ManifestError::Refused(format!("{}: {m}", self.path.display()))
    }

    /// The next block; the file must hold every block its header names.
    fn read(&mut self) -> Result<Block> {
        let block = self.next;
        let Some(line) = self.lines.next() else {
            return Err(self.bad(&format!(
                "it ends before block {block}, and its header says {}",
                self.header.to
            )));
        };
        let line = line.map_err(|e| node::io_at(&self.path, e))?;
        let out = parse_block(&line, block, &self.header.streams)
            .map_err(|m| self.bad(&format!("line for block {block}: {m}")))?;
        self.next += 1;
        Ok(out)
    }

    /// Read on to `block`, checking every line on the way.
    fn skip_to(&mut self, block: u64) -> Result<()> {
        while self.next < block {
            self.read()?;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        self.skip_to(self.header.to + 1)?;
        match self.lines.next() {
            None => Ok(()),
            // A damaged or cut-off end of a compressed file, not one more line.
            Some(Err(e)) => Err(node::io_at(&self.path, e).into()),
            Some(Ok(_)) => Err(self.bad(&format!("it goes on after block {}", self.header.to))),
        }
    }
}

/// The fields of one line, none of them twice. Each stays raw until its
/// own typed decoder checks it.
#[derive(Deserialize)]
#[serde(transparent)]
struct Fields<'a>(
    #[serde(borrow, deserialize_with = "crate::unique_map::unique_map")]
    BTreeMap<String, &'a RawValue>,
);

fn field<T: for<'de> Deserialize<'de>>(
    map: &mut BTreeMap<String, &RawValue>,
    key: &str,
) -> std::result::Result<T, String> {
    let v = map.remove(key).ok_or_else(|| format!("no {key}"))?;
    serde_json::from_str(v.get()).map_err(|e| format!("{key}: {e}"))
}

fn parse_block(line: &str, block: u64, streams: &[String]) -> std::result::Result<Block, String> {
    let Fields(mut map) = serde_json::from_str(line).map_err(|e| e.to_string())?;
    let is: u64 = field(&mut map, "block")?;
    if is != block {
        return Err(format!("it is block {is}"));
    }
    let out = Block {
        time_ns: field(&mut map, "time_ns")?,
        streams: streams
            .iter()
            .map(|s| field(&mut map, s))
            .collect::<std::result::Result<_, _>>()?,
        book: field(&mut map, "book")?,
    };
    match map.keys().next() {
        None => Ok(out),
        Some(k) => Err(format!("unknown field {k:?}")),
    }
}

/// A stream both files have: its name and its place in each.
struct Shared {
    name: String,
    a: usize,
    b: usize,
}

/// Which parts of one block differ, cause before effect: (part, text).
fn differences(a: &Block, b: &Block, shared: &[Shared]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for s in shared {
        let gone = match (&a.streams[s.a], &b.streams[s.b]) {
            (None, Some(_)) => "A",
            (Some(_), None) => "B",
            _ => continue,
        };
        out.push(("coverage".into(), format!("{}: missing in {gone}", s.name)));
    }
    if let (Some(x), Some(y)) = (&a.time_ns, &b.time_ns) {
        if x != y {
            out.push(("time".into(), format!("block time {x} in A, {y} in B")));
        }
    }
    for s in shared {
        let (Some(x), Some(y)) = (&a.streams[s.a], &b.streams[s.b]) else {
            continue;
        };
        if x == y {
            continue;
        }
        let what = if x.events == y.events {
            format!("{} events in both, contents or order differ", x.events)
        } else {
            format!("{} events in A, {} in B", x.events, y.events)
        };
        out.push((s.name.clone(), format!("{}: {what}", s.name)));
    }
    if let (Some(x), Some(y)) = (&a.book, &b.book) {
        if x != y {
            let same = (x.orders, x.levels) == (y.orders, y.levels);
            out.push((
                "book".into(),
                format!(
                    "book: {} orders on {} levels in A, {} on {} in B{}",
                    x.orders,
                    x.levels,
                    y.orders,
                    y.levels,
                    if same {
                        "; sizes, prices or queue order differ"
                    } else {
                        ""
                    }
                ),
            ));
        }
    }
    out
}

/// The range compared, and what of either file lies outside it.
fn extent(a: &Header, b: &Header, shared: &[Shared], first: u64, last: u64) -> String {
    let mut out = format!(
        "{}, blocks {first} to {last} ({} in both files)\n",
        a.coin,
        last - first + 1
    );
    for (name, h) in [("A", a), ("B", b)] {
        let only: Vec<&str> = h
            .streams
            .iter()
            .map(String::as_str)
            .filter(|s| shared.iter().all(|x| x.name != *s))
            .collect();
        if !only.is_empty() {
            let _ = writeln!(out, "not compared: {} (only in {name})", only.join(", "));
        }
        if (h.from, h.to) != (first, last) {
            let _ = writeln!(
                out,
                "not compared: the rest of {name}, which covers {} to {}",
                h.from, h.to
            );
        }
    }
    out
}

/// What the walk over the shared blocks adds up.
struct Tally<'a> {
    shared: &'a [Shared],
    /// Whether the books before the first block agree, if both are known.
    same_start: Option<bool>,
    /// Whether the books before the next block are both known and, as long as
    /// no block has differed, equal.
    known_before: bool,
    /// Blocks after which both books are known.
    books: u64,
    /// Per shared stream, blocks missing in both files.
    holes: Vec<u64>,
    /// Blocks that differ.
    differ: u64,
    /// The first block for each part, in block order.
    firsts: Vec<(u64, String)>,
    /// The report on the first block that differs.
    report: String,
}

impl Tally<'_> {
    fn add(&mut self, block: u64, x: &Block, y: &Block) {
        let known = x.book.is_some() && y.book.is_some();
        let known_before = std::mem::replace(&mut self.known_before, known);
        self.books += u64::from(known);
        for (s, n) in self.shared.iter().zip(&mut self.holes) {
            *n += u64::from(x.streams[s.a].is_none() && y.streams[s.b].is_none());
        }
        let found = differences(x, y, self.shared);
        if found.is_empty() {
            return;
        }
        if self.differ == 0 {
            self.report = format!("first difference: block {block}\n");
            for (_, text) in &found {
                let _ = writeln!(self.report, "  {text}");
            }
            if found.len() == 1 && found[0].0 == "book" {
                self.report.push_str(self.book_alone(known_before));
            }
        }
        self.differ += 1;
        for (part, _) in found {
            if !self.firsts.iter().any(|(_, p)| *p == part) {
                self.firsts.push((block, part));
            }
        }
    }

    /// What it means that only the book differs in the first such block.
    fn book_alone(&self, known_before: bool) -> &'static str {
        if self.shared.iter().all(|s| s.name != "diffs") {
            "  the diffs were not compared, so the cause may be there\n"
        } else if known_before {
            "  same diffs, different book: the two readers apply this block differently\n"
        } else {
            "  same diffs, but no equal books just before it: they may have differed earlier\n"
        }
    }

    fn finish(self, total: u64) -> Comparison {
        let mut out = self.report;
        if self.differ > 0 {
            let _ = writeln!(
                out,
                "{} blocks differ; first block for each part:",
                self.differ
            );
            for (block, part) in &self.firsts {
                let _ = writeln!(out, "  {part}: {block}");
            }
        }
        for (s, n) in self.shared.iter().zip(&self.holes) {
            if *n > 0 {
                let _ = writeln!(
                    out,
                    "not compared: {} of {n} blocks, missing in both files",
                    s.name
                );
            }
        }
        if self.books < total {
            let _ = writeln!(
                out,
                "not compared: the book after {} blocks, unknown in at least one file",
                total - self.books
            );
        }
        let differs = self.differ > 0 || self.same_start == Some(false);
        if !differs {
            let names: Vec<&str> = self.shared.iter().map(|s| s.name.as_str()).collect();
            let names = if names.is_empty() {
                "no stream".to_owned()
            } else {
                names.join(", ")
            };
            let _ = writeln!(
                out,
                "no difference in what was compared: {names}; the book after {} blocks",
                self.books
            );
        }
        Comparison {
            differs,
            first: self.firsts.first().map(|(b, _)| *b),
            text: out,
        }
    }
}

/// Compare two manifest files (plain, `.gz` or `.zst`).
///
/// # Errors
///
/// [`ManifestError`] when they cannot be compared: another coin or version,
/// no block in common, or a file that is damaged or cut short.
pub fn compare(a: &Path, b: &Path) -> Result<Comparison> {
    let (mut a, mut b) = (Reader::open(a)?, Reader::open(b)?);
    if a.header.coin != b.header.coin {
        return refuse(format!("A is {}, B is {}", a.header.coin, b.header.coin));
    }
    let first = a.header.from.max(b.header.from);
    let last = a.header.to.min(b.header.to);
    if first > last {
        return refuse("the two files have no block in common");
    }
    let place = |h: &Header, s: &str| h.streams.iter().position(|x| x == s);
    let shared: Vec<Shared> = Stream::ALL
        .iter()
        .filter_map(|s| {
            Some(Shared {
                name: s.name().to_owned(),
                a: place(&a.header, s.name())?,
                b: place(&b.header, s.name())?,
            })
        })
        .collect();
    let mut text = extent(&a.header, &b.header, &shared, first, last);
    let same_start = match (&a.header.start, &b.header.start) {
        (Some(x), Some(y)) if x.block == y.block => {
            if x != y {
                let _ = writeln!(
                    text,
                    "the starting books differ (after block {}): fix that first",
                    x.block
                );
            }
            Some(x == y)
        }
        _ => None,
    };
    let mut tally = Tally {
        shared: &shared,
        same_start,
        known_before: same_start == Some(true),
        books: 0,
        holes: vec![0; shared.len()],
        differ: 0,
        firsts: Vec::new(),
        report: String::new(),
    };
    a.skip_to(first)?;
    b.skip_to(first)?;
    for block in first..=last {
        tally.add(block, &a.read()?, &b.read()?);
    }
    a.finish()?;
    b.finish()?;
    let c = tally.finish(last - first + 1);
    Ok(Comparison {
        text: text + &c.text,
        ..c
    })
}
