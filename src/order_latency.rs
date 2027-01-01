//! Measure your own order latency in blocks (ROADMAP backlog B8,
//! `docs/order-latency.md`).
//!
//! The simulator takes its latency as an assumption
//! ([`SimConfig::latency`](crate::sim::SimConfig)): an action sent after
//! block `t` lands in block `t + k`. This module measures `k` instead, from
//! a log of when you sent each order and the node's own files, which say in
//! which block each order landed.
//!
//! **Clocks.** A send time is on your clock. A node line carries two times:
//! `block_time`, stamped by the chain when the block was made, and
//! `local_time`, the node's clock when it wrote the line. A strategy can
//! only react to a block once it can read it, so the block you "sent after"
//! is the last one your node had *written* by your send time
//! ([`Basis::NodeWrite`]), not the last one *stamped* by then
//! ([`Basis::BlockTime`]). A block is stamped a few blocks before a node
//! writes it, so the block-time basis counts blocks you had not seen yet as
//! seen, and reports a latency that is too short. The node-write basis is
//! only as good as the agreement between your clock and the node's, which
//! this module cannot measure: it reports what the data rules out and how
//! far the answer moves if the clocks disagree
//! ([`LatencyReport::sensitivity`]).
//!
//! Nothing here replays a book, so it needs no checkpoint: the book diffs
//! alone give the landing block of every order that rested, and the fills
//! add the orders that only took.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::hash::BuildHasher;
use std::io::BufRead;
use std::num::NonZeroU64;
use std::ops::RangeInclusive;

use rustc_hash::{FxHashMap, FxHashSet};
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::delays::{Action, Delays, Sample, nearest_rank};
use crate::node::{NodeError, parse_time_ns};
use crate::sim::{SimConfig, Tif};

/// One line of your order log: when you sent an order and, if you logged
/// them, when the exchange answered and when you sent its cancel. Times are
/// ns since the Unix epoch on your clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LogRow {
    /// The order's oid, from the exchange's answer (`resting.oid` or
    /// `filled.oid`).
    pub oid: u64,
    /// When you sent the order.
    pub sent_ns: u64,
    /// When the answer to the order arrived.
    pub ack_ns: Option<u64>,
    /// When you sent its cancel.
    pub cancel_sent_ns: Option<u64>,
    /// When the answer to the cancel arrived.
    pub cancel_ack_ns: Option<u64>,
    /// The order's time in force. Without it an order that took liquidity
    /// counts as a taker and one that only rested as post-only.
    pub tif: Option<Tif>,
}

/// Read an order log as CSV.
///
/// With a header line, columns are found by name, in any order: `oid` and
/// `sent_ns` are required, `ack_ns`, `cancel_sent_ns`, `cancel_ack_ns` and
/// `tif` (`alo`, `gtc` or `ioc`) are optional, other columns are ignored. Without a header the columns
/// are `oid,sent_ns,cancel_sent_ns,ack_ns,cancel_ack_ns`, so the file
/// `own-orders --sent` reads works here unchanged. Empty fields are
/// missing values; `#` starts a comment line. A byte-order mark before the
/// first line, which spreadsheets write into "CSV UTF-8", is passed over.
///
/// # Errors
///
/// A message naming the bad line, a missing or duplicate column, or a repeated oid.
pub fn read_log(r: impl BufRead) -> Result<Vec<LogRow>, String> {
    // Column of: oid, sent_ns, ack_ns, cancel_sent_ns, cancel_ack_ns.
    const NAMES: [&str; 5] = [
        "oid",
        "sent_ns",
        "ack_ns",
        "cancel_sent_ns",
        "cancel_ack_ns",
    ];
    let mut cols: [Option<usize>; 5] = [Some(0), Some(1), Some(3), Some(2), Some(4)];
    let mut tif_col = None;
    let mut out = Vec::new();
    let mut seen = FxHashSet::default();
    let mut first = true;
    for (i, line) in r.lines().enumerate() {
        let line = line.map_err(|e| e.to_string())?;
        let t = crate::own::without_mark(i, &line).trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = t.split(',').map(str::trim).collect();
        if std::mem::take(&mut first) && !t.starts_with(|c: char| c.is_ascii_digit()) {
            let column = |name: &str| {
                let mut matches = fields
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| f.eq_ignore_ascii_case(name));
                let first = matches.next().map(|(j, _)| j);
                if matches.next().is_some() {
                    return Err(format!("order log line {}: duplicate {name} column", i + 1));
                }
                Ok(first)
            };
            for (c, name) in cols.iter_mut().zip(NAMES) {
                *c = column(name)?;
            }
            tif_col = column("tif")?;
            if cols[0].is_none() || cols[1].is_none() {
                return Err(format!(
                    "order log line {}: the header needs the columns oid and sent_ns: {t:?}",
                    i + 1
                ));
            }
            continue;
        }
        let get = |c: usize, need: bool| -> Result<Option<u64>, String> {
            let bad = || format!("order log line {}: bad {}: {t:?}", i + 1, NAMES[c]);
            match cols[c].and_then(|j| fields.get(j)).copied() {
                None | Some("") if need => Err(bad()),
                None | Some("") => Ok(None),
                Some(s) => s.parse().map(Some).map_err(|_| bad()),
            }
        };
        let tif = match tif_col.and_then(|j: usize| fields.get(j)).copied() {
            None | Some("") => None,
            Some(s) if s.eq_ignore_ascii_case("alo") => Some(Tif::Alo),
            Some(s) if s.eq_ignore_ascii_case("gtc") => Some(Tif::Gtc),
            Some(s) if s.eq_ignore_ascii_case("ioc") => Some(Tif::Ioc),
            Some(_) => {
                return Err(format!(
                    "order log line {}: tif is alo, gtc or ioc: {t:?}",
                    i + 1
                ));
            }
        };
        let row = LogRow {
            oid: get(0, true)?.unwrap_or(0),
            sent_ns: get(1, true)?.unwrap_or(0),
            ack_ns: get(2, false)?,
            cancel_sent_ns: get(3, false)?,
            cancel_ack_ns: get(4, false)?,
            tif,
        };
        if !seen.insert(row.oid) {
            return Err(format!(
                "order log line {}: oid {} is listed twice",
                i + 1,
                row.oid
            ));
        }
        out.push(row);
    }
    Ok(out)
}

/// Which clock says that a block was there to react to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// The node's `local_time`: when your node wrote the block. The right
    /// basis for a strategy that reads its own node.
    NodeWrite,
    /// The chain's `block_time`. Blocks are stamped before any node writes
    /// them, so this counts unseen blocks as seen and reads short. Used
    /// when the files carry no `local_time`.
    BlockTime,
}

/// A node at the chain's head writes a block a fraction of a second after
/// its stamp. Past this median, it was catching up (or the files were
/// written later) and its write time says nothing about when a block
/// could be read live.
pub const MAX_WRITE_LAG_NS: i128 = 2_000_000_000;

/// Settings for [`measure`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LatencyConfig {
    /// The basis; `None` takes [`Basis::NodeWrite`] when every line has a
    /// `local_time` and the node kept up with the chain (median write lag
    /// under [`MAX_WRITE_LAG_NS`]), and [`Basis::BlockTime`] otherwise.
    pub basis: Option<Basis>,
    /// Your clock minus the basis clock, if you know it (ns). 0 says the
    /// two agree.
    pub clock_offset_ns: i64,
    /// Time from the node writing a line to your strategy having read it
    /// (ns). Only used on the node-write basis.
    pub feed_delay_ns: u64,
}

#[derive(Deserialize)]
struct DiffLine<'a> {
    #[serde(borrow, default)]
    local_time: Option<&'a str>,
    #[serde(borrow)]
    block_time: &'a str,
    block_number: u64,
    #[serde(borrow)]
    events: Vec<DiffEv<'a>>,
}

#[derive(Deserialize)]
struct DiffEv<'a> {
    oid: u64,
    #[serde(borrow)]
    coin: &'a str,
    #[serde(borrow)]
    raw_book_diff: &'a RawValue,
}

#[derive(Deserialize)]
struct FillLine<'a> {
    block_number: u64,
    #[serde(borrow, default)]
    block_time: Option<&'a str>,
    #[serde(borrow)]
    events: Vec<(IgnoredAny, FillEv<'a>)>,
}

#[derive(Deserialize)]
struct FillEv<'a> {
    #[serde(borrow)]
    coin: &'a str,
    oid: u64,
    #[serde(default)]
    crossed: bool,
    #[serde(default, borrow)]
    tid: Option<&'a RawValue>,
    #[serde(default, borrow)]
    dir: Option<&'a RawValue>,
}

/// The chain blocks of the scanned files and where your orders landed in
/// them. Built by [`scan`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    coin: String,
    heights: Vec<u64>,
    block_ns: Vec<u64>,
    /// Node write times, made non-decreasing; empty unless every line had
    /// one.
    local_ns: Vec<u64>,
    /// Blocks up to and including index `i` that touch the coin.
    touch_cum: Vec<u64>,
    /// Breaks in the block heights up to and including index `i`.
    gap_cum: Vec<u32>,
    repeated: usize,
    /// Repeats whose stamp or events differ from the copy kept.
    conflicts: usize,
    /// Hash of the block stamp and raw events of each kept line.
    sigs: Vec<u64>,
    has_fills: bool,
    /// oid -> index of the block with its `new` diff.
    rested: FxHashMap<u64, usize>,
    /// oid -> index of the first block where it took liquidity.
    took: FxHashMap<u64, usize>,
    /// oid -> index of the block with its `remove` diff.
    removed: FxHashMap<u64, usize>,
    added_twice: FxHashSet<u64>,
    /// (oid, block index) pairs with a fill.
    traded: FxHashSet<(u64, usize)>,
}

/// Read the next line into `buf`, newline included. `None` at the end;
/// `Some(false)` for a last line with no newline after it, which a node
/// still writing the file may have cut off.
pub(crate) fn next_line(r: &mut impl BufRead, buf: &mut String) -> std::io::Result<Option<bool>> {
    buf.clear();
    Ok(match r.read_line(buf)? {
        0 => None,
        _ => Some(buf.ends_with('\n')),
    })
}

/// Read the node's raw book diffs (`--batch-by-block` lines, oldest first)
/// and note where each order of `oids` on `coin` landed and was removed.
/// With `fills` (the node's fills over the same blocks), orders that only
/// took liquidity are found too, and a removal can be told from a fill,
/// which cancel latency needs.
///
/// A line whose height is not above the last one read is skipped as a
/// repeat (a node restart writes some blocks twice). A break in heights is
/// kept as a gap; no lag is measured across one.
///
/// A node appends to its current hour file, so the last line can be cut
/// off mid-write. A last line with no newline after it that does not
/// parse is skipped, in the diffs and in the fills, as the replay's loader
/// does. A malformed line anywhere else, or one that ends in a newline, is
/// an error.
///
/// # Errors
///
/// [`NodeError`] on a malformed line or a read failure.
pub fn scan<S: BuildHasher>(
    diffs: impl BufRead,
    fills: Option<Box<dyn BufRead>>,
    coin: &str,
    oids: &HashSet<u64, S>,
) -> Result<Scan, NodeError> {
    scan_window(diffs, fills, coin, oids, &(0..=u64::MAX))
}

/// File discovery can include neighbouring hours. Only the requested
/// heights contribute to the clocks, repeats and order lookups. Fills
/// are joined on these same heights.
///
/// # Errors
///
/// [`NodeError`] on a malformed line or a read failure.
pub fn scan_window<S: BuildHasher>(
    diffs: impl BufRead,
    fills: Option<Box<dyn BufRead>>,
    coin: &str,
    oids: &HashSet<u64, S>,
    heights: &RangeInclusive<u64>,
) -> Result<Scan, NodeError> {
    let mut s = Scan {
        coin: coin.to_owned(),
        has_fills: fills.is_some(),
        ..Scan::default()
    };
    let mut local_ok = true;
    let (mut touches, mut gaps, mut local_max) = (0u64, 0u32, 0u64);
    let mut diffs = diffs;
    let (mut buf, mut i) = (String::new(), 0usize);
    while let Some(complete) = next_line(&mut diffs, &mut buf)? {
        i += 1;
        let line = buf.trim_end_matches(['\n', '\r']);
        if line.trim().is_empty() {
            continue;
        }
        let rec = |msg: String| NodeError::Record {
            file: "diffs",
            line: i,
            msg,
        };
        let l = match serde_json::from_str::<DiffLine>(line) {
            // A node restart can repeat a window block after the upper bound.
            Ok(l) if !heights.contains(&l.block_number) => continue,
            Ok(l) => l,
            Err(_)
                if {
                    // A typed field outside the window may be unusable.
                    // Only skip a complete record with an unambiguous height.
                    #[derive(Deserialize)]
                    struct Height {
                        block_number: u64,
                    }
                    serde_json::from_str::<Height>(line)
                        .is_ok_and(|row| !heights.contains(&row.block_number))
                } =>
            {
                continue;
            }
            // Cut off mid-write: the file's last line, no newline yet.
            Err(_) if !complete => break,
            Err(e) => return Err(rec(e.to_string())),
        };
        // As in `check`, compare all event fields, even ones latency never
        // uses. Top-level key order and the node's write time may differ.
        let sig = crate::check::diff_content_hash(line.as_bytes()).map_err(rec)?;
        if s.heights.last().is_some_and(|&h| l.block_number <= h) {
            s.repeated += 1;
            if let Ok(at) = s.heights.binary_search(&l.block_number) {
                s.conflicts += usize::from(s.sigs[at] != sig);
            }
            continue;
        }
        if s.heights.last().is_some_and(|&h| l.block_number != h + 1) {
            gaps += 1;
        }
        let at = s.heights.len();
        s.heights.push(l.block_number);
        s.sigs.push(sig);
        // ChainClock and the lag calculations binary-search these stamps.
        // A later height cannot make an earlier block visible sooner.
        let ts = parse_time_ns(l.block_time).map_err(rec)?;
        if s.block_ns.last().is_some_and(|&prev| ts < prev) {
            return Err(rec(format!(
                "block time went backwards at height {}",
                l.block_number
            )));
        }
        s.block_ns.push(ts);
        match l.local_time.and_then(|t| parse_time_ns(t).ok()) {
            Some(t) if local_ok => {
                local_max = local_max.max(t);
                s.local_ns.push(local_max);
            }
            _ => local_ok = false,
        }
        let mut hit = false;
        for e in l.events.iter().filter(|e| e.coin == coin) {
            hit = true;
            if !oids.contains(&e.oid) {
                continue;
            }
            let raw = e.raw_book_diff.get().trim_start();
            if raw.starts_with('"') {
                s.removed.insert(e.oid, at);
            } else if raw
                .trim_start_matches('{')
                .trim_start()
                .starts_with("\"new\"")
                // A removal before the first observed add also proves
                // reuse, even when the older order predates this file.
                && (s.rested.insert(e.oid, at).is_some() || s.removed.contains_key(&e.oid))
            {
                s.added_twice.insert(e.oid);
            }
        }
        touches += u64::from(hit);
        s.touch_cum.push(touches);
        s.gap_cum.push(gaps);
    }
    if !local_ok {
        s.local_ns.clear();
    }
    if let Some(fills) = fills {
        scan_fills(&mut s, fills, coin, oids)?;
    }
    Ok(s)
}

/// The fills half of [`scan`]: which of `oids` traded in which block.
fn scan_fills<S: BuildHasher>(
    s: &mut Scan,
    mut fills: Box<dyn BufRead>,
    coin: &str,
    oids: &HashSet<u64, S>,
) -> Result<(), NodeError> {
    let (mut buf, mut i) = (String::new(), 0usize);
    while let Some(complete) = next_line(&mut fills, &mut buf)? {
        i += 1;
        let line = buf.trim_end_matches(['\n', '\r']);
        if line.trim().is_empty() {
            continue;
        }
        let l: FillLine = match serde_json::from_str(line) {
            Ok(l) => l,
            Err(_) if !complete => break,
            Err(e) => {
                return Err(NodeError::Record {
                    file: "fills",
                    line: i,
                    msg: e.to_string(),
                });
            }
        };
        let Ok(at) = s.heights.binary_search(&l.block_number) else {
            continue;
        };
        if let Some(time) = l.block_time {
            let bad = |msg| NodeError::Record {
                file: "fills",
                line: i,
                msg,
            };
            if parse_time_ns(time).map_err(bad)? != s.block_ns[at] {
                return Err(bad(format!(
                    "fill and diff times disagree at height {}",
                    l.block_number
                )));
            }
        }
        // Either leg can identify a transfer away from the book, even
        // when the other leg's order is the only one in the send log.
        // Some JSON adapters quote numeric trade IDs on just one leg.
        fn trade_id(value: &RawValue) -> &str {
            let raw = value.get();
            let digits = raw.trim_matches('"');
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                digits
            } else {
                raw
            }
        }
        let transfers: FxHashSet<_> = l
            .events
            .iter()
            .filter(|(_, f)| f.coin == coin && crate::node::known_transfer(f.dir))
            .filter_map(|(_, f)| f.tid.map(trade_id))
            .collect();
        for (_, f) in l.events {
            if f.coin != coin
                || !oids.contains(&f.oid)
                || crate::node::known_transfer(f.dir)
                || f.tid.is_some_and(|tid| transfers.contains(trade_id(tid)))
            {
                continue;
            }
            s.traded.insert((f.oid, at));
            if f.crossed {
                let first = s.took.entry(f.oid).or_insert(at);
                *first = (*first).min(at);
            }
        }
    }
    Ok(())
}

/// Why an order or a cancel in your log has no measured lag.
pub mod reason {
    /// No `new` diff and no taker fill for the oid in the scanned blocks:
    /// another coin, outside the files, rejected, or an order that neither
    /// rested nor traded.
    pub const NOT_IN_DATA: &str = "order not in the data";
    /// The same oid was added more than once.
    pub const ADDED_TWICE: &str = "order added twice";
    /// Sent before the first block of the files was there to see.
    pub const BEFORE_DATA: &str = "sent before the data starts";
    /// The landing block was already there to see when you say you sent
    /// it: the logged send time is too late, so your clock runs ahead of
    /// the basis clock, or the oid is wrong.
    pub const NOT_AFTER_SEND: &str = "landed in a block already seen at its send time";
    /// Block heights skip between the send and the landing.
    pub const GAP: &str = "gap in the data between send and landing";
    /// Cancel: no fills were given, so a removal can't be told from a fill.
    pub const CANCEL_NO_FILLS: &str = "cancel not measured without the fills";
    /// Cancel: the order has no `remove` diff in the scanned blocks.
    pub const CANCEL_NOT_REMOVED: &str = "canceled order not removed in the data";
    /// Cancel: the order traded in the block that removed it, so the fill
    /// may have removed it, not your cancel.
    pub const CANCEL_TRADED: &str = "order traded in the block that removed it";
}

/// Lags in blocks, as counts per lag, with the times behind them.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Series {
    /// Orders (or cancels) measured.
    pub measured: usize,
    /// Lag in replay blocks (blocks that touch the coin, the simulator's
    /// unit): lag -> count. A lag of `k` is `SimConfig::latency = k`.
    pub replay_blocks: BTreeMap<u64, usize>,
    /// The same lag in chain blocks: lag -> count.
    pub chain_blocks: BTreeMap<u64, usize>,
    /// Mean lag in replay blocks.
    pub mean_replay_blocks: Option<f64>,
    /// Time from the send to the landing block on the basis clock, in ms,
    /// after the clock offset: p50, p90, p99 and the largest.
    pub wait_ms: Option<[f64; 4]>,
    /// Not measured, by reason.
    pub excluded: BTreeMap<&'static str, usize>,
}

fn hist_quantile(hist: &BTreeMap<u64, usize>, p: f64) -> Option<u64> {
    let n: usize = hist.values().sum();
    if n == 0 {
        return None;
    }
    let rank = nearest_rank(p, n);
    let mut seen = 0;
    hist.iter()
        .find(|&(_, &c)| {
            seen += c;
            seen >= rank
        })
        .map(|(&k, _)| k)
}

impl Series {
    /// The lag in replay blocks that at least a share `p` of the measured
    /// orders met (nearest rank): `quantile(0.5)` is the median.
    #[must_use]
    pub fn quantile(&self, p: f64) -> Option<NonZeroU64> {
        hist_quantile(&self.replay_blocks, p).and_then(NonZeroU64::new)
    }

    /// The same quantile in chain blocks.
    #[must_use]
    pub fn quantile_chain(&self, p: f64) -> Option<u64> {
        hist_quantile(&self.chain_blocks, p)
    }
}

/// The placement lag again with the clock offset moved by `shift_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Shifted {
    /// Added to the clock offset, in ms. Positive: your clock is further
    /// ahead of the basis clock than assumed.
    pub shift_ms: i64,
    /// Orders measured at this shift.
    pub measured: usize,
    /// Orders set aside as landed in a block already seen when sent.
    pub not_after_send: usize,
    /// Median lag in replay blocks.
    pub p50: Option<u64>,
    /// 90th percentile.
    pub p90: Option<u64>,
    /// Mean.
    pub mean: Option<f64>,
}

/// What the data says about the clocks. None of it proves they agree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct ClockChecks {
    /// Smallest time from a send to its landing block on the basis clock,
    /// in ms, over every order found. Negative means an order landed
    /// before you say you sent it. On the node-write basis your clock can
    /// be ahead of the node's by at most this much.
    pub min_slack_ms: Option<f64>,
    /// Orders with an answer time.
    pub acked: usize,
    /// Send to answer, on your clock alone, in ms: p50, p90, p99, largest.
    pub round_trip_ms: Option<[f64; 4]>,
    /// Orders answered before the basis clock shows their landing block.
    /// On the node-write basis this is normal when the API server is ahead
    /// of your node.
    pub acked_before_landing_seen: usize,
    /// Lower bound on your clock minus the chain's, in ms: the largest
    /// `sent - block_time` of a landing block. Holds if a block is stamped
    /// after the orders in it were sent.
    pub you_minus_chain_min_ms: Option<f64>,
    /// Upper bound: the smallest `ack - block_time`. Holds if a block is
    /// stamped before its orders are answered.
    pub you_minus_chain_max_ms: Option<f64>,
}

/// One order's measured lag. Carries an oid: treat as private.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct OrderLag {
    /// The oid.
    pub oid: u64,
    /// `"place"` or `"cancel"`.
    pub kind: &'static str,
    /// What was sent, as [`crate::delays`] tells actions apart.
    pub action: Action,
    /// When it was sent, on your clock.
    pub sent_ns: u64,
    /// Height of the last block seen before the send.
    pub seen_height: u64,
    /// Height of the block the action landed in.
    pub landed_height: u64,
    /// Lag in replay blocks.
    pub replay_blocks: u64,
    /// Lag in chain blocks.
    pub chain_blocks: u64,
}

/// The lag of one kind of action, in replay blocks.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ActionLag {
    /// Actions measured.
    pub measured: usize,
    /// Median lag.
    pub p50: u64,
    /// 90th percentile.
    pub p90: u64,
    /// Mean.
    pub mean: f64,
}

/// The measured latency of your orders.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LatencyReport {
    /// The coin.
    pub coin: String,
    /// The clock that says a block was there to see.
    pub basis: Basis,
    /// Your clock minus the basis clock, as given (ns).
    pub clock_offset_ns: i64,
    /// Node write to strategy read, as given (ns).
    pub feed_delay_ns: u64,
    /// Chain blocks scanned, and their first and last heights.
    pub chain_blocks: usize,
    /// First height scanned.
    pub first_height: Option<u64>,
    /// Last height scanned.
    pub last_height: Option<u64>,
    /// Of them, blocks that touch the coin (replay blocks).
    pub replay_blocks: u64,
    /// Breaks in block height inside the files.
    pub gaps: u32,
    /// Lines skipped as repeats of a block already read.
    pub repeated_lines: usize,
    /// Of them, repeats whose stamp or events differ from the first copy.
    /// The first copy was used; which one is right is not known.
    pub conflicting_repeats: usize,
    /// `local_time - block_time` of the files in ms (p50, p99): how long
    /// after its stamp a block reached your node's disk. `None` without
    /// `local_time`.
    pub write_lag_ms: Option<[f64; 2]>,
    /// Median time between consecutive chain heights, in ms.
    /// `None` if no adjacent pair was observed.
    pub block_interval_ms: Option<f64>,
    /// The shortest lag the files allow, in replay blocks (p50, p90 over
    /// blocks): one more than the blocks already stamped when your node
    /// wrote a block. An order sent the instant you read a block can't
    /// land in a block stamped before that instant. Needs no order log,
    /// but holds only if the node's clock agrees with the chain's, which
    /// is not checked. `None` without `local_time`.
    pub floor_replay_blocks: Option<[u64; 2]>,
    /// Rows in the order log.
    pub given: usize,
    /// Placement latency.
    pub place: Series,
    /// Cancel latency.
    pub cancel: Series,
    /// The lag again by kind of action (`cancel`, `alo`, `taker`), of those
    /// measured.
    pub by_action: BTreeMap<&'static str, ActionLag>,
    /// Measured orders counted as post-only only because they rested, took
    /// nothing, and the log gives no `tif`: a GTC order among them is
    /// counted wrong.
    pub tif_assumed: usize,
    /// Placement lag on the block-time basis with the same offset, for
    /// comparison: (median, 90th percentile, mean) in replay blocks. `None`
    /// when that is the basis already.
    pub block_time_basis: Option<(Option<u64>, Option<u64>, Option<f64>)>,
    /// The placement lag with the clock offset moved.
    pub sensitivity: Vec<Shifted>,
    /// What the data says about the clocks.
    pub clock: ClockChecks,
    /// What in the data says the numbers above should not be trusted as
    /// they stand. Empty does not mean the clocks agree: a clock that runs
    /// behind leaves no trace without answer times.
    pub warnings: Vec<String>,
    /// One row per measured order and cancel. Private: carries oids.
    pub orders: Vec<OrderLag>,
}

impl LatencyReport {
    /// Simulator settings with the latency at quantile `p` of the measured
    /// placements; `None` if nothing was measured.
    #[must_use]
    pub fn sim_config(&self, p: f64) -> Option<SimConfig> {
        self.place.quantile(p).map(|latency| SimConfig {
            latency,
            ..SimConfig::default()
        })
    }

    /// The measured lags as delays to draw from
    /// ([`Simulator::with_delays`](crate::sim::Simulator::with_delays)), in
    /// stretches of `run_ns` ([`Delays::DEFAULT_RUN_NS`]). `fixed` gives a
    /// kind of action a constant instead, in the order of [`Action::ALL`].
    /// Read [`Self::warnings`] first: they apply to these delays too.
    ///
    /// # Errors
    ///
    /// As [`Delays::measured`]: a kind neither measured nor in `fixed`.
    pub fn delays(
        &self,
        run_ns: NonZeroU64,
        fixed: [Option<NonZeroU64>; 3],
    ) -> Result<Delays, String> {
        let samples = self.orders.iter().filter_map(|o| {
            Some(Sample {
                sent_ns: o.sent_ns,
                action: o.action,
                blocks: NonZeroU64::new(o.replay_blocks)?,
            })
        });
        Delays::measured(samples, run_ns, fixed)
    }

    /// A plain-text summary. It holds no oid, price or address.
    #[must_use]
    #[allow(clippy::too_many_lines)] // one line of output after another
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        let basis = match self.basis {
            Basis::NodeWrite => "node write time (local_time)",
            Basis::BlockTime => {
                "block time: READS SHORT, blocks are stamped before a node has them"
            }
        };
        let _ = writeln!(
            s,
            "{}: {} chain blocks, {} touch the coin",
            self.coin, self.chain_blocks, self.replay_blocks
        );
        let _ = writeln!(s, "basis: {basis}");
        for w in &self.warnings {
            let _ = writeln!(s, "WARNING: {w}");
        }
        #[allow(clippy::cast_precision_loss)] // shown to 0.1 ms
        let _ = writeln!(
            s,
            "clock offset {:.1} ms, feed delay {:.1} ms (both as given, not measured)",
            self.clock_offset_ns as f64 / 1e6,
            self.feed_delay_ns as f64 / 1e6
        );
        if let (Some([p50, p99]), Some(iv)) = (self.write_lag_ms, self.block_interval_ms) {
            let _ = writeln!(
                s,
                "the node wrote a block {p50:.0} ms after its stamp (p99 {p99:.0} ms); blocks come {iv:.0} ms apart"
            );
        }
        if let Some([p50, p90]) = self.floor_replay_blocks {
            let _ = writeln!(
                s,
                "by then later blocks were stamped: no order sent on reading a block can beat {p50} replay blocks (p90 {p90}), if the node's clock agrees with the chain's"
            );
        }
        if self.gaps > 0 || self.repeated_lines > 0 {
            let _ = writeln!(
                s,
                "gaps in heights: {}  repeated lines skipped: {} ({} with different content)",
                self.gaps, self.repeated_lines, self.conflicting_repeats
            );
        }
        for (name, ser) in [("orders", &self.place), ("cancels", &self.cancel)] {
            let total = ser.measured + ser.excluded.values().sum::<usize>();
            if total == 0 {
                continue;
            }
            let _ = writeln!(s, "\n{name}: {} measured of {total}", ser.measured);
            for (why, n) in &ser.excluded {
                let _ = writeln!(s, "  not measured, {why}: {n}");
            }
            if ser.measured == 0 {
                continue;
            }
            let _ = writeln!(s, "  lag in replay blocks (the simulator's latency): count");
            for (k, n) in &ser.replay_blocks {
                let _ = writeln!(s, "  {k:>5}: {n}");
            }
            let q = |p| ser.quantile(p).map_or(0, NonZeroU64::get);
            let c = |p| ser.quantile_chain(p).unwrap_or(0);
            let _ = writeln!(
                s,
                "  replay blocks p50 {} p90 {} p99 {} mean {:.2}; chain blocks p50 {} p90 {} p99 {}",
                q(0.5),
                q(0.9),
                q(0.99),
                ser.mean_replay_blocks.unwrap_or(0.0),
                c(0.5),
                c(0.9),
                c(0.99)
            );
            if let Some([a, b, c, d]) = ser.wait_ms {
                let _ = writeln!(
                    s,
                    "  send to landing block on the basis clock: p50 {a:.0} ms, p90 {b:.0}, p99 {c:.0}, max {d:.0}"
                );
            }
        }
        if !self.by_action.is_empty() {
            let _ = writeln!(s, "\nby action (replay blocks):");
            for (name, x) in &self.by_action {
                let _ = writeln!(
                    s,
                    "  {name:<6}  {:>6} measured  p50 {} p90 {} mean {:.2}",
                    x.measured, x.p50, x.p90, x.mean
                );
            }
            if self.tif_assumed > 0 {
                let _ = writeln!(
                    s,
                    "  {} orders count as alo because they rested and took nothing: log a tif column to be sure",
                    self.tif_assumed
                );
            }
        }
        if let Some((p50 @ Some(_), p90, mean)) = self.block_time_basis {
            let _ = writeln!(
                s,
                "\non block time instead the orders would read p50 {} p90 {} mean {:.2}: too short, do not use",
                p50.unwrap_or(0),
                p90.unwrap_or(0),
                mean.unwrap_or(0.0)
            );
        }
        if self.place.measured > 0 {
            let _ = writeln!(s, "\nif your clock is off (orders, replay blocks):");
            let _ = writeln!(
                s,
                "  shift ms  measured  landed-before-sent  p50  p90   mean"
            );
            for x in &self.sensitivity {
                let _ = writeln!(
                    s,
                    "  {:>+8}  {:>8}  {:>18}  {:>3}  {:>3}  {:>5.2}",
                    x.shift_ms,
                    x.measured,
                    x.not_after_send,
                    x.p50.unwrap_or(0),
                    x.p90.unwrap_or(0),
                    x.mean.unwrap_or(0.0)
                );
            }
        }
        let c = &self.clock;
        let _ = writeln!(
            s,
            "\nclock checks (they can show a clock is wrong, not that it is right):"
        );
        if let Some(m) = c.min_slack_ms {
            let _ = writeln!(
                s,
                "  smallest send-to-landing time: {m:.1} ms (negative: an order landed before its send time)"
            );
        }
        if let Some([a, b, cc, d]) = c.round_trip_ms {
            let _ = writeln!(
                s,
                "  send to answer, your clock only ({} orders): p50 {a:.0} ms, p90 {b:.0}, p99 {cc:.0}, max {d:.0}",
                c.acked
            );
            let _ = writeln!(
                s,
                "  answered before the landing block shows on the basis clock: {}",
                c.acked_before_landing_seen
            );
        }
        match (c.you_minus_chain_min_ms, c.you_minus_chain_max_ms) {
            (Some(lo), Some(hi)) => {
                let verdict = if lo <= hi {
                    ""
                } else {
                    "  INCONSISTENT: a clock drifted or an oid is wrong"
                };
                let _ = writeln!(
                    s,
                    "  your clock minus block time lies in [{lo:.0}, {hi:.0}] ms{verdict}"
                );
            }
            (Some(lo), None) => {
                let _ = writeln!(
                    s,
                    "  your clock minus block time is at least {lo:.0} ms (no answer times: no upper bound)"
                );
            }
            _ => {}
        }
        if let (Some(p50), Some(p90)) = (self.place.quantile(0.5), self.place.quantile(0.9)) {
            let _ = writeln!(
                s,
                "\nsimulator latency: {p50} blocks (median), {p90} (90th percentile). Run both."
            );
        }
        s
    }
}

fn quantiles_ms(v: &mut [i128], ps: &[f64]) -> Option<Vec<f64>> {
    v.sort_unstable();
    sorted_quantiles_ms(v, ps)
}

fn sorted_quantiles_ms(v: &[i128], ps: &[f64]) -> Option<Vec<f64>> {
    if v.is_empty() {
        return None;
    }
    #[allow(clippy::cast_precision_loss)] // ns to ms for display
    Some(
        ps.iter()
            .map(|p| {
                let rank = nearest_rank(*p, v.len());
                v[rank - 1] as f64 / 1e6
            })
            .collect(),
    )
}

fn four(v: &mut [i128]) -> Option<[f64; 4]> {
    quantiles_ms(v, &[0.5, 0.9, 0.99, 1.0]).map(|q| [q[0], q[1], q[2], q[3]])
}

#[allow(clippy::cast_precision_loss)] // ns to ms for display
fn ms(ns: i128) -> f64 {
    ns as f64 / 1e6
}

/// Why a lag could not be taken, or the lag.
enum Lag {
    Ok {
        seen: usize,
        replay: u64,
        chain: u64,
        wait_ns: i128,
    },
    No(&'static str),
}

/// When the node had each chain block, for placing a send time among
/// *all* chain blocks, not only those that touch one coin
/// ([`Scan::chain_clock`]). `own-orders --sent` counts its lag with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainClock {
    heights: Vec<u64>,
    clock_ns: Vec<u64>,
    gap_cum: Vec<u32>,
    basis: Basis,
    wanted_node_write: bool,
}

impl ChainClock {
    /// The clock the blocks are placed by.
    #[must_use]
    pub fn basis(&self) -> Basis {
        self.basis
    }

    /// The lines carry node write times, but they were not used: the node
    /// wrote the file while catching up (median write lag over
    /// [`MAX_WRITE_LAG_NS`]), so block stamps stand in and lags read short.
    #[must_use]
    pub fn fell_back(&self) -> bool {
        self.wanted_node_write && self.basis == Basis::BlockTime
    }

    /// Height of the last chain block the node had at `ns`; `None` when
    /// `ns` is before the first block read.
    #[must_use]
    pub fn seen_height(&self, ns: u64) -> Option<u64> {
        let n = self.clock_ns.partition_point(|&c| c <= ns);
        n.checked_sub(1).map(|i| self.heights[i])
    }

    /// When the block at `height` was seen, on [`Self::basis`]; `None` when
    /// it is not in the file.
    #[must_use]
    pub fn seen_ns(&self, height: u64) -> Option<u64> {
        let i = self.heights.binary_search(&height).ok()?;
        Some(self.clock_ns[i])
    }

    /// Blocks are missing from the file between heights `a` and `b`, so a
    /// count of blocks across them means nothing.
    #[must_use]
    pub fn gap_between(&self, a: u64, b: u64) -> bool {
        let at = |h: u64| {
            self.heights
                .partition_point(|&x| x <= h)
                .checked_sub(1)
                .map(|i| self.gap_cum[i])
        };
        at(a) != at(b)
    }
}

impl Scan {
    /// The basis `want` gives on this data: node write time when every
    /// line has one and the node was not catching up, else block time.
    fn pick_basis(&self, want: Option<Basis>, behind: bool) -> Basis {
        let has_local = !self.local_ns.is_empty();
        match want {
            Some(Basis::NodeWrite) if has_local => Basis::NodeWrite,
            None if has_local && !behind => Basis::NodeWrite,
            _ => Basis::BlockTime,
        }
    }

    /// Node write time minus block stamp per block, sorted, and whether
    /// its median says the node was catching up.
    fn write_lag(&self) -> (Vec<i128>, bool) {
        let mut write_lag: Vec<i128> = self
            .local_ns
            .iter()
            .zip(&self.block_ns)
            .map(|(&l, &b)| i128::from(l) - i128::from(b))
            .collect();
        write_lag.sort_unstable();
        let behind = write_lag
            .get(write_lag.len() / 2)
            .is_some_and(|&m| m > MAX_WRITE_LAG_NS);
        (write_lag, behind)
    }

    /// Every chain block read and when the node had it, on the basis
    /// [`measure`] would pick for `want` (`None`: node write time unless
    /// the node was catching up).
    #[must_use]
    pub fn chain_clock(&self, want: Option<Basis>) -> ChainClock {
        let behind = want.is_none() && self.write_lag().1;
        let basis = self.pick_basis(want, behind);
        ChainClock {
            heights: self.heights.clone(),
            clock_ns: self.clock(basis).to_vec(),
            gap_cum: self.gap_cum.clone(),
            basis,
            wanted_node_write: want != Some(Basis::BlockTime) && !self.local_ns.is_empty(),
        }
    }

    fn clock(&self, basis: Basis) -> &[u64] {
        match basis {
            Basis::NodeWrite => &self.local_ns,
            Basis::BlockTime => &self.block_ns,
        }
    }

    /// The lag of an action sent at `sent_ns` (your clock) that landed in
    /// block index `at`, with blocks seen `shift_ns` after the basis clock
    /// shows them.
    fn lag(&self, basis: Basis, sent_ns: u64, shift_ns: i128, at: usize) -> Lag {
        let clock = self.clock(basis);
        let t = i128::from(sent_ns) - shift_ns;
        let n = clock.partition_point(|&c| i128::from(c) <= t);
        let Some(seen) = n.checked_sub(1) else {
            return Lag::No(reason::BEFORE_DATA);
        };
        if at <= seen {
            return Lag::No(reason::NOT_AFTER_SEND);
        }
        if self.gap_cum[at] != self.gap_cum[seen] {
            return Lag::No(reason::GAP);
        }
        Lag::Ok {
            seen,
            replay: self.touch_cum[at] - self.touch_cum[seen],
            chain: self.heights[at] - self.heights[seen],
            wait_ns: i128::from(clock[at]) - t,
        }
    }

    /// One more than the replay blocks already stamped when each block was
    /// written: (p50, p90). Blocks written after the last stamp in the
    /// files are left out, since later blocks are not there to count.
    fn floor(&self) -> Option<[u64; 2]> {
        let mut hist: BTreeMap<u64, usize> = BTreeMap::new();
        for (i, &l) in self.local_ns.iter().enumerate() {
            let n = self.block_ns.partition_point(|&b| b <= l);
            // The first later stamp brackets the write. A gap up to and
            // including that height could hide another stamped coin block.
            if n < self.block_ns.len() && n > i && self.gap_cum[i] == self.gap_cum[n] {
                *hist
                    .entry(self.touch_cum[n - 1] - self.touch_cum[i] + 1)
                    .or_default() += 1;
            }
        }
        Some([hist_quantile(&hist, 0.5)?, hist_quantile(&hist, 0.9)?])
    }

    /// Where an order landed: its `new` diff, or its first taker fill.
    fn landed(&self, oid: u64) -> Option<usize> {
        match (self.rested.get(&oid), self.took.get(&oid)) {
            (Some(&a), Some(&b)) => Some(a.min(b)),
            (a, b) => a.or(b).copied(),
        }
    }

    /// How an order that landed was sent, as far as its delay goes.
    fn placed_as(&self, r: &LogRow) -> Action {
        match r.tif {
            Some(Tif::Gtc | Tif::Ioc) => Action::Taker,
            None if self.took.contains_key(&r.oid) => Action::Taker,
            Some(Tif::Alo) | None => Action::PostOnly,
        }
    }

    fn place_series(
        &self,
        log: &[LogRow],
        basis: Basis,
        shift_ns: i128,
        rows: Option<&mut Vec<OrderLag>>,
    ) -> Series {
        self.series(log, basis, shift_ns, rows, "place", |r| {
            if self.added_twice.contains(&r.oid) {
                return Some(Err(reason::ADDED_TWICE));
            }
            Some(
                self.landed(r.oid)
                    .map(|at| (r.sent_ns, at))
                    .ok_or(reason::NOT_IN_DATA),
            )
        })
    }

    fn cancel_series(
        &self,
        log: &[LogRow],
        basis: Basis,
        shift_ns: i128,
        rows: Option<&mut Vec<OrderLag>>,
    ) -> Series {
        self.series(log, basis, shift_ns, rows, "cancel", |r| {
            let sent = r.cancel_sent_ns?;
            if !self.has_fills {
                return Some(Err(reason::CANCEL_NO_FILLS));
            }
            // The last removal need not belong to this send log entry.
            if self.added_twice.contains(&r.oid) {
                return Some(Err(reason::ADDED_TWICE));
            }
            Some(match self.removed.get(&r.oid) {
                None => Err(reason::CANCEL_NOT_REMOVED),
                Some(&at) if self.traded.contains(&(r.oid, at)) => Err(reason::CANCEL_TRADED),
                Some(&at) => Ok((sent, at)),
            })
        })
    }

    fn series(
        &self,
        log: &[LogRow],
        basis: Basis,
        shift_ns: i128,
        mut rows: Option<&mut Vec<OrderLag>>,
        kind: &'static str,
        pick: impl Fn(&LogRow) -> Option<Result<(u64, usize), &'static str>>,
    ) -> Series {
        let mut out = Series::default();
        let mut waits = Vec::new();
        let mut sum = 0u64;
        for r in log {
            let lag = match pick(r) {
                None => continue,
                Some(Err(why)) => Lag::No(why),
                Some(Ok((sent, at))) => {
                    let lag = self.lag(basis, sent, shift_ns, at);
                    if let (
                        Lag::Ok {
                            seen,
                            replay,
                            chain,
                            ..
                        },
                        Some(rows),
                    ) = (&lag, rows.as_deref_mut())
                    {
                        rows.push(OrderLag {
                            oid: r.oid,
                            kind,
                            action: if kind == "cancel" {
                                Action::Cancel
                            } else {
                                self.placed_as(r)
                            },
                            sent_ns: sent,
                            seen_height: self.heights[*seen],
                            landed_height: self.heights[at],
                            replay_blocks: *replay,
                            chain_blocks: *chain,
                        });
                    }
                    lag
                }
            };
            match lag {
                Lag::No(why) => *out.excluded.entry(why).or_default() += 1,
                Lag::Ok {
                    replay,
                    chain,
                    wait_ns,
                    ..
                } => {
                    out.measured += 1;
                    sum += replay;
                    *out.replay_blocks.entry(replay).or_default() += 1;
                    *out.chain_blocks.entry(chain).or_default() += 1;
                    waits.push(wait_ns);
                }
            }
        }
        #[allow(clippy::cast_precision_loss)] // counts far below 2^52
        if out.measured > 0 {
            out.mean_replay_blocks = Some(sum as f64 / out.measured as f64);
        }
        out.wait_ms = four(&mut waits);
        out
    }

    fn clock_checks(&self, log: &[LogRow], basis: Basis, shift_ns: i128) -> ClockChecks {
        let clock = self.clock(basis);
        let mut c = ClockChecks::default();
        let mut trips = Vec::new();
        let (mut slack, mut lo, mut hi): (Option<i128>, Option<i128>, Option<i128>) =
            (None, None, None);
        for r in log {
            if self.added_twice.contains(&r.oid) {
                continue;
            }
            let Some(at) = self.landed(r.oid) else {
                continue;
            };
            let sent = i128::from(r.sent_ns);
            let stamp = i128::from(self.block_ns[at]);
            let d = i128::from(clock[at]) - (sent - shift_ns);
            slack = Some(slack.map_or(d, |s| s.min(d)));
            lo = Some(lo.map_or(sent - stamp, |x| x.max(sent - stamp)));
            if let Some(ack) = r.ack_ns.map(i128::from) {
                c.acked += 1;
                trips.push(ack - sent);
                hi = Some(hi.map_or(ack - stamp, |x| x.min(ack - stamp)));
                if ack - shift_ns < i128::from(clock[at]) {
                    c.acked_before_landing_seen += 1;
                }
            }
        }
        c.min_slack_ms = slack.map(ms);
        c.you_minus_chain_min_ms = lo.map(ms);
        c.you_minus_chain_max_ms = hi.map(ms);
        c.round_trip_ms = four(&mut trips);
        c
    }
}

fn warnings(
    scan: &Scan,
    basis: Basis,
    write_lag: &[i128],
    behind: bool,
    place: &Series,
    you_minus_chain_ms: (Option<f64>, Option<f64>),
) -> Vec<String> {
    let mut w = Vec::new();
    if behind {
        w.push(format!(
            "the node wrote these blocks a median {:.0} s after their stamps: it was catching up, or the files were written later, so its write time does not say when a block could be read",
            ms(write_lag[write_lag.len() / 2]) / 1e3
        ));
    }
    if write_lag.first().is_some_and(|&m| m < 0) {
        w.push(
            "a block was written before its own stamp: the node's clock runs behind the chain's"
                .into(),
        );
    }
    if basis == Basis::BlockTime {
        w.push(if scan.local_ns.is_empty() {
            "the files carry no usable local_time, so lags count from block stamps and read too short: a block is stamped before any node can read it".into()
        } else {
            "lags count from block stamps and read too short: a block is stamped before any node can read it".into()
        });
    }
    let early = place
        .excluded
        .get(reason::NOT_AFTER_SEND)
        .copied()
        .unwrap_or(0);
    if early > 0 {
        w.push(format!(
            "{early} of {} orders landed in a block already seen at their send time, which can't happen: the logged send times are too late, so your clock runs ahead of the basis clock, the offset is wrong, or oids are mismatched. The orders still measured are biased the same way: do not use these numbers",
            early + place.measured
        ));
    }
    match you_minus_chain_ms {
        (Some(lo), Some(hi)) if lo > hi => w.push(format!(
            "no single clock difference fits every order (needs at least {lo:.0} ms and at most {hi:.0} ms): a clock drifted, or oids are mismatched"
        )),
        (_, Some(hi)) if hi < 0.0 => w.push(format!(
            "an order was answered {:.0} ms before its block's stamp: your clock runs behind the chain's by at least that", -hi
        )),
        (Some(lo), _) if lo > 0.0 => w.push(format!(
            "an order was sent {lo:.0} ms after the stamp of the block it landed in: your clock runs ahead of the chain's by at least that, or block stamps are not what this check assumes"
        )),
        _ => {}
    }
    if scan.conflicts > 0 {
        w.push(format!(
            "{} blocks appear twice with different content; the first copy was used. Run `hyperghost check`",
            scan.conflicts
        ));
    }
    if scan.gap_cum.last().is_some_and(|&g| g > 0) {
        w.push("block heights skip inside the files: run `hyperghost check`".into());
    }
    if place.measured > 0 && place.measured < 30 {
        w.push(format!(
            "only {} orders measured: the percentiles are rough",
            place.measured
        ));
    }
    w
}

fn by_action(orders: &[OrderLag]) -> BTreeMap<&'static str, ActionLag> {
    let mut out = BTreeMap::new();
    for a in Action::ALL {
        let mut hist: BTreeMap<u64, usize> = BTreeMap::new();
        let (mut n, mut sum) = (0usize, 0u64);
        for o in orders.iter().filter(|o| o.action == a) {
            *hist.entry(o.replay_blocks).or_default() += 1;
            n += 1;
            sum += o.replay_blocks;
        }
        let (Some(p50), Some(p90)) = (hist_quantile(&hist, 0.5), hist_quantile(&hist, 0.9)) else {
            continue;
        };
        #[allow(clippy::cast_precision_loss)] // counts far below 2^52
        let mean = sum as f64 / n as f64;
        out.insert(
            a.name(),
            ActionLag {
                measured: n,
                p50,
                p90,
                mean,
            },
        );
    }
    out
}

/// The unit the log's send times seem to be in, if not ns: a time in ns
/// since the epoch has 19 digits from 2001 to 2262.
fn wrong_unit(log: &[LogRow]) -> Option<&'static str> {
    unit_of(log.iter().map(|r| r.sent_ns).collect())
}

/// [`wrong_unit`] on bare send times.
pub(crate) fn unit_of(mut sent: Vec<u64>) -> Option<&'static str> {
    sent.sort_unstable();
    match *sent.get(sent.len() / 2)? {
        0..100_000_000_000 => Some("seconds"),
        100_000_000_000..100_000_000_000_000 => Some("milliseconds"),
        100_000_000_000_000..100_000_000_000_000_000 => Some("microseconds"),
        _ => None,
    }
}

/// Offsets tried in [`LatencyReport::sensitivity`], in ms.
pub const SHIFTS_MS: [i64; 6] = [-100, -50, -20, 20, 50, 100];

/// Measure the lag of every order and cancel in `log` against the blocks
/// of `scan`.
///
/// An order sent at `s` (your clock) "saw" the last block the basis clock
/// shows at `s - clock_offset - feed_delay`; its lag is the number of
/// blocks from that one to the block it landed in, at least 1. In replay
/// blocks that is the `k` of [`SimConfig::latency`](crate::sim::SimConfig):
/// a simulated order sent after the same block with latency `k` lands in
/// the same block.
#[must_use]
pub fn measure(scan: &Scan, log: &[LogRow], cfg: LatencyConfig) -> LatencyReport {
    let (write_lag, behind) = scan.write_lag();
    let basis = scan.pick_basis(cfg.basis, behind);
    let feed = if basis == Basis::NodeWrite {
        i128::from(cfg.feed_delay_ns)
    } else {
        0
    };
    let shift = i128::from(cfg.clock_offset_ns) + feed;
    let mut orders = Vec::new();
    let place = scan.place_series(log, basis, shift, Some(&mut orders));
    let cancel = scan.cancel_series(log, basis, shift, Some(&mut orders));
    let untyped: FxHashSet<u64> = log
        .iter()
        .filter(|r| r.tif.is_none())
        .map(|r| r.oid)
        .collect();
    let tif_assumed = orders
        .iter()
        .filter(|o| o.action == Action::PostOnly && untyped.contains(&o.oid))
        .count();
    let brief = |s: &Series| {
        (
            hist_quantile(&s.replay_blocks, 0.5),
            hist_quantile(&s.replay_blocks, 0.9),
            s.mean_replay_blocks,
        )
    };
    let block_time_basis = (basis == Basis::NodeWrite).then(|| {
        brief(&scan.place_series(log, Basis::BlockTime, i128::from(cfg.clock_offset_ns), None))
    });
    let sensitivity = SHIFTS_MS
        .iter()
        .map(|&shift_ms| {
            let s = scan.place_series(log, basis, shift + i128::from(shift_ms) * 1_000_000, None);
            let (p50, p90, mean) = brief(&s);
            Shifted {
                shift_ms,
                measured: s.measured,
                not_after_send: s.excluded.get(reason::NOT_AFTER_SEND).copied().unwrap_or(0),
                p50,
                p90,
                mean,
            }
        })
        .collect();
    let mut gaps: Vec<i128> = scan
        .block_ns
        .windows(2)
        .zip(scan.gap_cum.windows(2))
        .filter(|(_, gaps)| gaps[0] == gaps[1])
        .map(|(w, _)| i128::from(w[1]) - i128::from(w[0]))
        .collect();
    let clock = scan.clock_checks(log, basis, shift);
    // The stamp check is on your clock as corrected by the offset given.
    let off = ms(i128::from(cfg.clock_offset_ns));
    let bounds = (
        clock.you_minus_chain_min_ms.map(|x| x - off),
        clock.you_minus_chain_max_ms.map(|x| x - off),
    );
    let mut warnings = warnings(scan, basis, &write_lag, behind, &place, bounds);
    if let Some(unit) = wrong_unit(log) {
        warnings.insert(
            0,
            format!(
                "the send times look like {unit} since the epoch, not ns: nothing below means anything until the log is in ns"
            ),
        );
    }
    LatencyReport {
        coin: scan.coin.clone(),
        basis,
        clock_offset_ns: cfg.clock_offset_ns,
        feed_delay_ns: if basis == Basis::NodeWrite {
            cfg.feed_delay_ns
        } else {
            0
        },
        chain_blocks: scan.heights.len(),
        first_height: scan.heights.first().copied(),
        last_height: scan.heights.last().copied(),
        replay_blocks: scan.touch_cum.last().copied().unwrap_or(0),
        gaps: scan.gap_cum.last().copied().unwrap_or(0),
        repeated_lines: scan.repeated,
        conflicting_repeats: scan.conflicts,
        write_lag_ms: sorted_quantiles_ms(&write_lag, &[0.5, 0.99]).map(|q| [q[0], q[1]]),
        block_interval_ms: quantiles_ms(&mut gaps, &[0.5]).map(|q| q[0]),
        floor_replay_blocks: scan.floor(),
        given: log.len(),
        place,
        cancel,
        by_action: by_action(&orders),
        tif_assumed,
        block_time_basis,
        sensitivity,
        clock,
        warnings,
        orders,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_boundary_for_latency_histogram() {
        let hist = std::collections::BTreeMap::from([(1, 243), (9, 57)]);
        assert_eq!(super::hist_quantile(&hist, 0.81), Some(1));
        assert_eq!(super::hist_quantile(&hist, 0.810_001), Some(9));
    }

    const T0: u64 = 1_797_448_590_000_000_000; // 2026-12-16T19:16:30 UTC

    fn stamp(ns: u64) -> String {
        crate::live::demo::local_time(ns)
    }

    /// Blocks 100 ms apart from height 10, each written 250 ms after its
    /// stamp. `events[i]` are the diff events of block `10 + i`.
    fn diffs(events: &[&str]) -> String {
        let mut out = String::new();
        for (i, ev) in events.iter().enumerate() {
            let bt = T0 + i as u64 * 100_000_000;
            let _ = writeln!(
                out,
                "{{\"local_time\":\"{}\",\"block_time\":\"{}\",\"block_number\":{},\"events\":[{ev}]}}",
                stamp(bt + 250_000_000),
                stamp(bt),
                10 + i
            );
        }
        out
    }

    fn new(oid: u64, coin: &str) -> String {
        format!(
            r#"{{"user":"0x01","oid":{oid},"coin":"{coin}","side":"B","px":"1","raw_book_diff":{{"new":{{"sz":"1"}}}}}}"#
        )
    }

    fn remove(oid: u64) -> String {
        format!(
            r#"{{"user":"0x01","oid":{oid},"coin":"SOL","side":"B","px":"1","raw_book_diff":"remove"}}"#
        )
    }

    fn scan_of(d: &str, fills: Option<&str>, oids: &[u64]) -> Scan {
        let oids: HashSet<u64> = oids.iter().copied().collect();
        let fills = fills.map(|f| Box::new(std::io::Cursor::new(f.to_owned())) as Box<dyn BufRead>);
        scan(d.as_bytes(), fills, "SOL", &oids).unwrap()
    }

    fn row(oid: u64, sent_ns: u64) -> LogRow {
        LogRow {
            oid,
            sent_ns,
            ..LogRow::default()
        }
    }

    /// A node still writing its hour file can leave the last line cut off.
    /// Only that line is forgiven: no newline after it, nothing behind it.
    #[test]
    fn a_cut_off_last_line_is_skipped_and_any_other_bad_line_is_an_error() {
        let mine = new(5, "SOL");
        let d = diffs(&["", &mine, ""]);
        let whole = scan_of(&d, None, &[5]);
        let cut = r#"{"local_time":"2026-12-16T19:28:19.5","block_num"#;
        let oids: HashSet<u64> = HashSet::from([5]);
        let run = |diffs: String, fills: Option<String>| {
            let fills = fills.map(|f| Box::new(std::io::Cursor::new(f)) as Box<dyn BufRead>);
            scan(diffs.as_bytes(), fills, "SOL", &oids)
        };
        // Cut off at the end, in the diffs and in the fills: as if absent.
        let fill = format!(
            "{{\"block_number\":11,\"events\":[[\"0x01\",{}]]}}\n",
            r#"{"coin":"SOL","oid":5,"crossed":false}"#
        );
        let with_fills = run(d.clone(), Some(fill.clone())).unwrap();
        assert_eq!(run(format!("{d}{cut}"), None).unwrap(), whole);
        assert_eq!(
            run(format!("{d}{cut}"), Some(format!("{fill}{cut}"))).unwrap(),
            with_fills
        );
        // The same text with a newline after it is a complete, bad line.
        for (diffs, fills, file, line) in [
            (format!("{d}{cut}\n"), None, "diffs", 4),
            (format!("{cut}\n{d}"), None, "diffs", 1),
            (d.clone(), Some(format!("{fill}{cut}\n")), "fills", 2),
            (d.clone(), Some(format!("{cut}\n{fill}")), "fills", 1),
        ] {
            match run(diffs, fills) {
                Err(NodeError::Record {
                    file: f, line: l, ..
                }) => assert_eq!((f, l), (file, line)),
                other => panic!("{file} line {line}: {other:?}"),
            }
        }
    }

    #[test]
    fn clock_choice_and_percentiles_use_the_same_write_lags() {
        let mut d = String::new();
        for (i, lag_s) in [4, 0, 3, 1].into_iter().enumerate() {
            let block = T0 + i as u64 * 5_000_000_000;
            let _ = writeln!(
                d,
                r#"{{"block_number":{i},"block_time":"{}","local_time":"{}","events":[]}}"#,
                stamp(block),
                stamp(block + lag_s * 1_000_000_000),
            );
        }
        let s = scan_of(&d, None, &[]);
        // The upper middle value (3s) triggers fallback. Nearest-rank
        // p50 for the same even sample is the lower middle value (1s).
        for (want, expected) in [
            (None, Basis::BlockTime),
            (Some(Basis::NodeWrite), Basis::NodeWrite),
            (Some(Basis::BlockTime), Basis::BlockTime),
        ] {
            let cfg = LatencyConfig {
                basis: want,
                ..LatencyConfig::default()
            };
            let r = measure(&s, &[], cfg);
            assert_eq!(s.chain_clock(want).basis(), expected);
            assert_eq!(r.basis, expected);
            assert_eq!(r.write_lag_ms, Some([1000.0, 4000.0]));
            assert!(r.warnings.iter().any(|w| w.contains("catching up")));
        }
    }

    #[test]
    fn lag_counts_from_the_last_block_written_not_stamped() {
        // Blocks 10..=17. SOL is touched in 10, 12, 13, 16. Order 5 lands
        // in block 16.
        let other = new(9, "SOL");
        let eth = new(8, "ETH");
        let mine = new(5, "SOL");
        let d = diffs(&[&other, &eth, &other, &other, "", "", &mine, ""]);
        let s = scan_of(&d, None, &[5]);
        // Sent 20 ms after block 12 was written (T0 + 200 + 250 ms). By
        // then blocks 13 and 14 are stamped, not written.
        let sent = T0 + 470_000_000;
        let r = measure(&s, &[row(5, sent)], LatencyConfig::default());
        assert_eq!(r.basis, Basis::NodeWrite);
        assert_eq!(r.place.measured, 1);
        // Chain: 16 - 12. Replay: SOL blocks after 12 up to 16 are 13, 16.
        assert_eq!(r.place.chain_blocks, BTreeMap::from([(4, 1)]));
        assert_eq!(r.place.replay_blocks, BTreeMap::from([(2, 1)]));
        assert_eq!(r.orders[0].seen_height, 12);
        assert_eq!(r.orders[0].landed_height, 16);
        // On block time the last block "seen" is 14: lag 2 chain, 1 replay.
        assert_eq!(r.block_time_basis, Some((Some(1), Some(1), Some(1.0))));
        let b = measure(
            &s,
            &[row(5, sent)],
            LatencyConfig {
                basis: Some(Basis::BlockTime),
                ..LatencyConfig::default()
            },
        );
        assert_eq!(b.place.chain_blocks, BTreeMap::from([(2, 1)]));
        assert_eq!(b.block_time_basis, None);
        assert_eq!(r.sim_config(0.5).unwrap().latency.get(), 2);
        assert_eq!(r.write_lag_ms, Some([250.0, 250.0]));
        assert_eq!(r.block_interval_ms, Some(100.0));
        // When a block is written, the next two are stamped. Counted in
        // SOL blocks from 10, 11, 12, 13, 14: 12 and 13 (+1), 12 and 13,
        // 13, none, 16. Block 15 is written after the last stamp.
        assert_eq!(r.floor_replay_blocks, Some([2, 3]));
    }

    #[test]
    fn offset_and_feed_delay_move_the_block_seen() {
        let mine = new(5, "SOL");
        let o = new(9, "SOL");
        let d = diffs(&[&o, &o, &o, &o, &o, &o, &mine, &o]);
        let s = scan_of(&d, None, &[5]);
        let sent = T0 + 470_000_000; // block 12 written 20 ms ago
        let lag = |clock_offset_ns, feed_delay_ns| {
            let r = measure(
                &s,
                &[row(5, sent)],
                LatencyConfig {
                    basis: None,
                    clock_offset_ns,
                    feed_delay_ns,
                },
            );
            r.place.quantile(0.5).map(NonZeroU64::get)
        };
        assert_eq!(lag(0, 0), Some(4));
        // The strategy reads a line 30 ms after the node wrote it: block
        // 12 was not read yet.
        assert_eq!(lag(0, 30_000_000), Some(5));
        // Your clock is 30 ms ahead of the node's: the same.
        assert_eq!(lag(30_000_000, 0), Some(5));
        // Your clock is 90 ms behind: block 13 was written by then.
        assert_eq!(lag(-90_000_000, 0), Some(3));
        let r = measure(&s, &[row(5, sent)], LatencyConfig::default());
        let at = |ms| r.sensitivity.iter().find(|x| x.shift_ms == ms).unwrap().p50;
        assert_eq!(at(20), Some(4));
        assert_eq!(at(50), Some(5));
        assert_eq!(at(-100), Some(3));
    }

    #[test]
    fn orders_that_cannot_be_measured_are_counted_by_reason() {
        let o = new(9, "SOL");
        let twice = new(6, "SOL");
        let mine = new(5, "SOL");
        let mut d = diffs(&[&o, &twice, &twice, &mine]);
        // A gap: the next line goes from height 13 to 20.
        let late = new(7, "SOL");
        let _ = writeln!(
            d,
            "{{\"local_time\":\"{}\",\"block_time\":\"{}\",\"block_number\":20,\"events\":[{late}]}}",
            stamp(T0 + 1_250_000_000),
            stamp(T0 + 1_000_000_000)
        );
        // Block 12 again, with other events, is skipped and counted.
        d.push_str(diffs(&["", "", &o]).lines().nth(2).unwrap());
        d.push('\n');
        let s = scan_of(&d, None, &[4, 5, 6, 7]);
        let log = [
            row(4, T0 + 300_000_000), // never appears
            row(6, T0 + 300_000_000), // added twice
            row(5, T0),               // before block 10 was written
            row(7, T0 + 560_000_000), // seen 13, landed 20: across the gap
            row(5 + 100, T0),         // not asked for in the scan
        ];
        let r = measure(&s, &log, LatencyConfig::default());
        assert_eq!(r.gaps, 1);
        assert_eq!(r.repeated_lines, 1);
        assert_eq!(r.conflicting_repeats, 1);
        assert_eq!(r.place.measured, 0);
        assert_eq!(
            r.place.excluded,
            BTreeMap::from([
                (reason::NOT_IN_DATA, 2),
                (reason::ADDED_TWICE, 1),
                (reason::BEFORE_DATA, 1),
                (reason::GAP, 1),
            ])
        );
        // A send time after the landing block was written: the clock is off.
        let r = measure(&s, &[row(5, T0 + 900_000_000)], LatencyConfig::default());
        assert_eq!(
            r.place.excluded,
            BTreeMap::from([(reason::NOT_AFTER_SEND, 1)])
        );
        assert!(r.clock.min_slack_ms.unwrap() < 0.0);
        assert!(
            r.warnings
                .iter()
                .any(|w| w.contains("1 of 1 orders landed in a block already seen"))
        );
        assert_eq!(r.sim_config(0.5), None);
    }

    #[test]
    fn takers_land_at_their_first_crossed_fill_and_cancels_need_fills() {
        let o = new(9, "SOL");
        let mine = new(5, "SOL");
        let gone5 = remove(5);
        let gone6 = remove(6);
        let rest6 = new(6, "SOL");
        let d = diffs(&[&o, &o, &format!("{mine},{rest6}"), &o, &gone6, &gone5, &o]);
        let fill = |height: u64, oid: u64, crossed: bool| {
            format!(
                "{{\"local_time\":\"x\",\"block_time\":\"{}\",\"block_number\":{height},\"events\":[[\"0x01\",{{\"coin\":\"SOL\",\"oid\":{oid},\"crossed\":{crossed}}}]]}}\n",
                stamp(T0 + (height - 10) * 100_000_000)
            )
        };
        // Order 3 only took (block 13). Order 6 traded as a maker in the
        // block that removed it (14). Order 5 was canceled in block 15.
        let fills = format!("{}{}", fill(13, 3, true), fill(14, 6, false));
        let log = [
            row(3, T0 + 360_000_000), // block 11 written at +350
            LogRow {
                cancel_sent_ns: Some(T0 + 560_000_000), // block 13 written at +550
                ..row(5, T0 + 260_000_000)
            },
            LogRow {
                cancel_sent_ns: Some(T0 + 560_000_000),
                ..row(6, T0 + 260_000_000)
            },
        ];
        let s = scan_of(&d, Some(&fills), &[3, 5, 6]);
        let r = measure(&s, &log, LatencyConfig::default());
        assert_eq!(r.place.measured, 3);
        assert_eq!(r.place.chain_blocks, BTreeMap::from([(2, 3)]));
        assert_eq!(r.cancel.measured, 1);
        assert_eq!(r.cancel.chain_blocks, BTreeMap::from([(2, 1)]));
        assert_eq!(
            r.cancel.excluded,
            BTreeMap::from([(reason::CANCEL_TRADED, 1)])
        );
        // Without fills the taker is not found and no cancel is measured.
        let s = scan_of(&d, None, &[3, 5, 6]);
        let r = measure(&s, &log, LatencyConfig::default());
        assert_eq!(r.place.measured, 2);
        assert_eq!(r.cancel.measured, 0);
        assert_eq!(
            r.cancel.excluded,
            BTreeMap::from([(reason::CANCEL_NO_FILLS, 2)])
        );
    }

    #[test]
    fn answers_bound_the_clock_against_block_time() {
        let o = new(9, "SOL");
        let mine = new(5, "SOL");
        let d = diffs(&[&o, &o, &o, &mine, &o]);
        let s = scan_of(&d, None, &[5]);
        // Landed in block 13, stamped T0 + 300 ms, written T0 + 550 ms.
        let log = [LogRow {
            ack_ns: Some(T0 + 420_000_000),
            ..row(5, T0 + 260_000_000)
        }];
        let checks = measure(&s, &log, LatencyConfig::default()).clock;
        assert_eq!(checks.acked, 1);
        assert_eq!(checks.round_trip_ms, Some([160.0; 4]));
        assert_eq!(checks.you_minus_chain_min_ms, Some(-40.0));
        assert_eq!(checks.you_minus_chain_max_ms, Some(120.0));
        assert_eq!(checks.acked_before_landing_seen, 1);
        assert_eq!(checks.min_slack_ms, Some(290.0));
        // An answer before the block's stamp can't be: the bounds cross.
        let log = [LogRow {
            ack_ns: Some(T0 + 280_000_000),
            ..row(5, T0 + 310_000_000)
        }];
        let r = measure(&s, &log, LatencyConfig::default());
        assert!(r.clock.you_minus_chain_min_ms > r.clock.you_minus_chain_max_ms);
        assert!(r.to_text().contains("INCONSISTENT"));
        assert!(
            r.warnings
                .iter()
                .any(|w| w.contains("no single clock difference"))
        );
        // Order 5 lands in block 16 (stamped +600 ms, written +850). Sent
        // at +580 it had seen block 13: lag 3. Logged by a clock 200 ms
        // behind, it seems to have seen only block 11: lag 5.
        let d = diffs(&[&o, &o, &o, &o, &o, &o, &mine, &o]);
        let s = scan_of(&d, None, &[5]);
        let slow = row(5, T0 + 380_000_000);
        let r = measure(&s, &[slow], LatencyConfig::default());
        assert_eq!(r.place.chain_blocks, BTreeMap::from([(5, 1)]));
        // Nothing in the data shows it: the only warning is the sample.
        assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
        assert!(r.warnings[0].contains("only 1 orders measured"));
        // An answer time does: the order was answered before its block
        // was stamped.
        let log = [LogRow {
            ack_ns: Some(T0 + 480_000_000),
            ..slow
        }];
        let r = measure(&s, &log, LatencyConfig::default());
        assert!(
            r.warnings
                .iter()
                .any(|w| w.contains("answered 120 ms before its block's stamp")),
            "{:?}",
            r.warnings
        );
    }

    #[test]
    fn without_local_time_the_basis_is_block_time() {
        let d = format!(
            "{{\"block_time\":\"{}\",\"block_number\":1,\"events\":[]}}\n{{\"block_time\":\"{}\",\"block_number\":2,\"events\":[{}]}}\n",
            stamp(T0),
            stamp(T0 + 100_000_000),
            new(5, "SOL")
        );
        let s = scan_of(&d, None, &[5]);
        let cfg = LatencyConfig {
            basis: Some(Basis::NodeWrite),
            feed_delay_ns: 5,
            ..LatencyConfig::default()
        };
        let r = measure(&s, &[row(5, T0 + 1)], cfg);
        assert_eq!(r.basis, Basis::BlockTime);
        assert_eq!(r.feed_delay_ns, 0);
        assert_eq!(r.write_lag_ms, None);
        assert_eq!(r.place.chain_blocks, BTreeMap::from([(1, 1)]));
        assert!(r.to_text().contains("READS SHORT"));
    }

    /// A spreadsheet saves "CSV UTF-8" with a byte-order mark before the
    /// first field. It is no part of a column's name or of an oid.
    #[test]
    fn a_byte_order_mark_before_the_log_is_passed_over() {
        let rows = read_log("\u{feff}oid,sent_ns\n5,100\n".as_bytes()).unwrap();
        assert_eq!(rows, vec![row(5, 100)]);
        let rows = read_log("\u{feff}5,100,\n6,200,\n".as_bytes()).unwrap();
        assert_eq!(rows, vec![row(5, 100), row(6, 200)]);
        // On a later line it is still damage.
        assert!(read_log("oid,sent_ns\n\u{feff}5,100\n".as_bytes()).is_err());
    }

    #[test]
    fn log_columns_by_header_or_by_position() {
        let by_name = "ack_ns,oid,note,sent_ns\n# c\n120,5,x,100\n,6,,200\n";
        let rows = read_log(by_name.as_bytes()).unwrap();
        assert_eq!(
            rows,
            vec![
                LogRow {
                    oid: 5,
                    sent_ns: 100,
                    ack_ns: Some(120),
                    ..LogRow::default()
                },
                row(6, 200)
            ]
        );
        // The own-orders file: oid,sent_ns,cancel_sent_ns, then the answers.
        let rows = read_log("5,100,\n6,200,300,250,350\n".as_bytes()).unwrap();
        assert_eq!(rows[0], row(5, 100));
        assert_eq!(
            rows[1],
            LogRow {
                oid: 6,
                sent_ns: 200,
                ack_ns: Some(250),
                cancel_sent_ns: Some(300),
                cancel_ack_ns: Some(350),
                tif: None,
            }
        );
        let rows = read_log("oid,sent_ns,tif\n5,1,ALO\n6,2,\n7,3,ioc\n".as_bytes()).unwrap();
        let tifs: Vec<_> = rows.iter().map(|r| r.tif).collect();
        assert_eq!(tifs, [Some(Tif::Alo), None, Some(Tif::Ioc)]);
        assert!(
            read_log("oid,sent_ns,tif\n5,1,fok\n".as_bytes())
                .unwrap_err()
                .contains("tif")
        );
        assert!(
            read_log("oid,when\n5,1\n".as_bytes())
                .unwrap_err()
                .contains("sent_ns")
        );
        assert!(
            read_log("5,abc\n".as_bytes())
                .unwrap_err()
                .contains("line 1")
        );
        assert!(
            read_log("5,1\n5,2\n".as_bytes())
                .unwrap_err()
                .contains("twice")
        );
    }

    #[test]
    fn repeats_compare_stamp_and_all_events_regardless_of_key_order() {
        let event = new(9, "BTC");
        let first = format!(
            r#"{{"events":[{event}],"block_number":10,"block_time":"{}","local_time":"{}"}}"#,
            stamp(T0),
            stamp(T0 + 1),
        );
        let conflicts = |again: &str| {
            let s = scan_of(&format!("{first}\n{again}\n"), None, &[]);
            assert_eq!(s.repeated, 1);
            s.conflicts
        };
        assert_eq!(conflicts(&first.replace("0x01", "0x02")), 1);
        assert_eq!(conflicts(&first.replace(&stamp(T0), &stamp(T0 + 2))), 1);
        assert_eq!(conflicts(&first.replace(&stamp(T0 + 1), &stamp(T0 + 2))), 0);
        let canonical = diffs(&[&event]);
        assert_eq!(conflicts(&canonical), 0);
        assert_eq!(conflicts(&canonical.replace("0x01", "0x02")), 1);
        assert_eq!(conflicts(&canonical.replace("]}", r#"],"extra":[]}"#)), 0);
    }

    #[test]
    fn a_second_different_copy_of_a_block_is_counted_and_warned() {
        let o = new(9, "SOL");
        let mine = new(5, "SOL");
        let mut d = diffs(&[&o, &o, &o, &mine]);
        // Block 11 again, written later, same content: a plain repeat.
        let again = diffs(&["", &o])
            .lines()
            .nth(1)
            .unwrap()
            .replace("19:16:30.35", "19:16:39.35");
        assert_ne!(again, d.lines().nth(1).unwrap());
        d.push_str(&again);
        d.push('\n');
        // Block 12 again with other events: a conflict.
        d.push_str(diffs(&["", "", &mine]).lines().nth(2).unwrap());
        d.push('\n');
        let r = measure(
            &scan_of(&d, None, &[5]),
            &[row(5, T0 + 360_000_000)],
            LatencyConfig::default(),
        );
        assert_eq!((r.repeated_lines, r.conflicting_repeats), (2, 1));
        assert!(
            r.warnings
                .iter()
                .any(|w| w.contains("1 blocks appear twice with different content"))
        );
        assert_eq!(r.place.chain_blocks, BTreeMap::from([(2, 1)]));
    }

    #[test]
    fn a_clock_ahead_is_called_ahead_and_the_right_offset_clears_it() {
        let o = new(9, "SOL");
        let mine = new(5, "SOL");
        let d = diffs(&[&o, &o, &o, &o, &o, &o, &mine, &o]);
        let s = scan_of(&d, None, &[5]);
        // Landed in block 16 (stamped +600 ms, written +850). Truly sent
        // at +580 having seen block 13; logged by a clock 400 ms ahead.
        let log = [row(5, T0 + 980_000_000)];
        let r = measure(&s, &log, LatencyConfig::default());
        assert_eq!(r.place.measured, 0);
        let text = r.warnings.join("\n");
        assert!(
            text.contains("your clock runs ahead of the basis clock"),
            "{text}"
        );
        assert!(
            text.contains("runs ahead of the chain's by at least"),
            "{text}"
        );
        assert!(!text.contains("behind"), "{text}");
        // With the offset given, the lag is right and no clock warning is left.
        let cfg = LatencyConfig {
            clock_offset_ns: 400_000_000,
            ..LatencyConfig::default()
        };
        let r = measure(&s, &log, cfg);
        assert_eq!(r.place.chain_blocks, BTreeMap::from([(3, 1)]));
        assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
        assert!(r.warnings[0].contains("only 1 orders measured"));
    }

    #[test]
    fn send_times_in_another_unit_are_named() {
        let o = new(9, "SOL");
        let mine = new(5, "SOL");
        let s = scan_of(&diffs(&[&o, &o, &o, &mine]), None, &[5]);
        for (div, unit) in [
            (1_000, "microseconds"),
            (1_000_000, "milliseconds"),
            (1_000_000_000, "seconds"),
        ] {
            let r = measure(
                &s,
                &[row(5, (T0 + 260_000_000) / div)],
                LatencyConfig::default(),
            );
            assert_eq!(r.place.excluded, BTreeMap::from([(reason::BEFORE_DATA, 1)]));
            assert!(
                r.warnings[0].contains(&format!("look like {unit}")),
                "{:?}",
                r.warnings
            );
            let text = r.to_text();
            assert!(
                !text.contains("on block time instead") && !text.contains("shift ms"),
                "{text}"
            );
        }
        assert_eq!(wrong_unit(&[row(5, T0)]), None);
    }

    #[test]
    fn quantiles_are_nearest_rank() {
        let h = BTreeMap::from([(2, 5), (3, 4), (9, 1)]);
        assert_eq!(hist_quantile(&h, 0.5), Some(2));
        assert_eq!(hist_quantile(&h, 0.51), Some(3));
        assert_eq!(hist_quantile(&h, 0.9), Some(3));
        assert_eq!(hist_quantile(&h, 0.91), Some(9));
        assert_eq!(hist_quantile(&h, 0.0), Some(2));
        assert_eq!(hist_quantile(&BTreeMap::new(), 0.5), None);
    }
}
