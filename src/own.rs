//! Replay your own orders against the simulator (ROADMAP M29,
//! `docs/own-orders.md`).
//!
//! The test a trader trusts most: take the orders you really sent, put each
//! one through the [`Simulator`] as a hypothetical twin with the real order
//! hidden from it ([`Simulator::submit_replacing`]), and set the twin's
//! fills beside the fills you got. The twin never reads its order's own
//! trades.
//!
//! Your orders are picked by address from the node's book diffs
//! ([`oids_of_users`]) or by oid from a Hyperliquid API export
//! ([`oids_in_export`]). Addresses are only used to pick oids: nothing here
//! stores or reports them.
//!
//! **Latency.** Node data says in which block an order reached the book,
//! not when it was sent. Without send times, `k` is a delay: the twin
//! lands `k - 1` blocks after the real order, and its cancel `k - 1` blocks
//! after the real cancel, so `k = 1` reproduces the real timing and should
//! match best; if another `k` matches better, the model is biased, not
//! slow. With send times from your own logs ([`read_sent`]) the twin is
//! sent when you sent the order and lands `k` blocks later, the latency
//! you really had is measured per order ([`OwnReport::lag_blocks`]), and
//! the best `k` is a fit. Blocks are the replay's blocks (blocks that touch
//! the coin), as everywhere in the simulator; [`OwnReport::lag_heights`]
//! gives the same lag in chain blocks.
//!
//! "When you sent it" is placed among the blocks by a clock. Pass a
//! [`ChainClock`] built from the raw diffs
//! ([`crate::order_latency::Scan::chain_clock`]): it holds every chain
//! block, not only the coin's, and the time the node *wrote* each one. An
//! order is sent after the last block the node had by then. Without one,
//! the blocks' own stamps over the coin's blocks stand in, and both lags
//! are wrong in known directions ([`OwnReport::lag_basis`],
//! [`OwnReport::warnings`]): a block is stamped a few blocks before any
//! node has it, so the replay lag reads short, and the chain lag is counted
//! from the last block that touched the coin, so it reads long on a quiet
//! coin.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::BuildHasher;
use std::io::BufRead;

use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

use crate::book::Book;
use crate::event::{Class, Event, EventKind, RemoveReason, Side};
use crate::fidelity::{Fate, Truth, block_of_events, exact_place, truths};
use crate::node::NodeError;
use crate::num::Scale;
use crate::order_latency::{Basis, ChainClock};
use crate::reconcile::Reconciled;
use crate::replay::ReplayError;
use crate::sim::{Flow, Liquidity, OrderId, SimConfig, Simulator, Status, Tif};

/// When you sent an order, and its cancel if you canceled it, by your own
/// clock (ns since the Unix epoch).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sent {
    /// Send time of the order.
    pub place_ns: u64,
    /// Send time of its cancel.
    pub cancel_ns: Option<u64>,
}

#[derive(Deserialize)]
struct DiffLine<'a> {
    #[serde(default)]
    block_number: Option<u64>,
    #[serde(borrow)]
    events: Vec<DiffEvent<'a>>,
}

#[derive(Deserialize)]
struct DiffEvent<'a> {
    #[serde(borrow)]
    user: &'a str,
    oid: u64,
    #[serde(borrow)]
    coin: &'a str,
}

/// The oids of `coin` placed by any of `users` in node raw book diffs
/// (`--batch-by-block` lines), in blocks `from..=to` (either end open
/// when `None`). A bounded read requires block numbers. Addresses are
/// compared without regard to case.
///
/// # Errors
///
/// [`NodeError`] on a read error or a malformed line.
pub fn oids_of_users(
    diffs: impl BufRead,
    coin: &str,
    users: &[String],
    from: Option<u64>,
    to: Option<u64>,
) -> Result<FxHashSet<u64>, NodeError> {
    let mut out = FxHashSet::default();
    let mut diffs = diffs;
    let (mut buf, mut i) = (String::new(), 0usize);
    while let Some(complete) = crate::order_latency::next_line(&mut diffs, &mut buf)? {
        i += 1;
        let line = buf.trim_end_matches(['\n', '\r']);
        if line.trim().is_empty() {
            continue;
        }
        let l: DiffLine<'_> = match serde_json::from_str(line) {
            Ok(l) => l,
            // A node still writing the file can cut its last line off:
            // skipped, as the replay's loader does. Any other bad line is
            // an error.
            Err(_) if !complete => break,
            Err(e) => {
                return Err(NodeError::Record {
                    file: "diffs",
                    line: i,
                    msg: e.to_string(),
                });
            }
        };
        if let Some(b) = l.block_number {
            if from.is_some_and(|f| b < f) {
                continue;
            }
            if to.is_some_and(|t| b > t) {
                continue; // not `break`: a restarted node can rewind (node #136)
            }
        } else if from.is_some() || to.is_some() {
            return Err(NodeError::Record {
                file: "diffs",
                line: i,
                msg: "a block range requires block_number".into(),
            });
        }
        for e in l.events {
            if e.coin == coin && users.iter().any(|u| u.trim().eq_ignore_ascii_case(e.user)) {
                out.insert(e.oid);
            }
        }
    }
    Ok(out)
}

/// The oids of `coin` in a Hyperliquid info API export: the JSON of a
/// `userFills`, `userFillsByTime`, `historicalOrders` or `openOrders`
/// response, or any JSON holding such records. Every object with a
/// numeric `oid` and a `coin` equal to `coin` counts, at any depth.
///
/// # Errors
///
/// When the text is not JSON.
pub fn oids_in_export(json: &str, coin: &str) -> Result<FxHashSet<u64>, serde_json::Error> {
    fn walk(v: &serde_json::Value, coin: &str, out: &mut FxHashSet<u64>) {
        match v {
            serde_json::Value::Object(m) => {
                if let (Some(oid), Some(c)) = (
                    m.get("oid").and_then(serde_json::Value::as_u64),
                    m.get("coin").and_then(serde_json::Value::as_str),
                ) {
                    if c == coin {
                        out.insert(oid);
                    }
                }
                for x in m.values() {
                    walk(x, coin, out);
                }
            }
            serde_json::Value::Array(a) => {
                for x in a {
                    walk(x, coin, out);
                }
            }
            _ => {}
        }
    }
    let v: serde_json::Value = serde_json::from_str(json)?;
    let mut out = FxHashSet::default();
    walk(&v, coin, &mut out);
    Ok(out)
}

/// Line `i` of a file (from 0) without the byte-order mark that
/// spreadsheets write before the first line of a "CSV UTF-8" file. With it,
/// the first field is no number and no column name.
pub(crate) fn without_mark(i: usize, line: &str) -> &str {
    match line.strip_prefix('\u{feff}') {
        Some(rest) if i == 0 => rest,
        _ => line,
    }
}

/// Read send times: CSV lines `oid,sent_ns` or `oid,sent_ns,cancel_sent_ns`
/// (the last field may be empty). With a header, these columns are
/// read by name in any order. Other columns, such as `ack_ns`, are
/// ignored. Blank lines, `#` comments and a leading byte-order mark
/// are skipped.
///
/// # Errors
///
/// A message naming the bad line. An oid on two lines is an error: one of
/// the two times would be dropped without a word.
pub fn read_sent(r: impl BufRead) -> Result<FxHashMap<u64, Sent>, String> {
    let mut out = FxHashMap::default();
    let mut cols = [Some(0), Some(1), Some(2)];
    let mut first = true;
    for (i, line) in r.lines().enumerate() {
        let line = line.map_err(|e| e.to_string())?;
        let t = without_mark(i, &line).trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let bad = |what: &str| format!("send times line {}: {what}: {t:?}", i + 1);
        let fields: Vec<_> = t.split(',').map(str::trim).collect();
        if std::mem::take(&mut first) && !t.starts_with(|c: char| c.is_ascii_digit()) {
            for (col, name) in cols.iter_mut().zip(["oid", "sent_ns", "cancel_sent_ns"]) {
                let mut matches = fields
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| f.eq_ignore_ascii_case(name));
                *col = matches.next().map(|(j, _)| j);
                if matches.next().is_some() {
                    return Err(bad(&format!("duplicate {name} column")));
                }
            }
            if cols[0].is_none() || cols[1].is_none() {
                return Err(bad("expected oid and sent_ns columns"));
            }
            continue;
        }
        let [oid, place, cancel] = cols.map(|c| c.and_then(|j| fields.get(j).copied()));
        let oid = oid.and_then(|s| s.parse().ok()).ok_or_else(|| bad("oid"))?;
        let place_ns = place
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| bad("sent_ns"))?;
        let cancel_ns = match cancel {
            None | Some("") => None,
            Some(s) => Some(s.parse().map_err(|_| bad("cancel_sent_ns"))?),
        };
        let row = Sent {
            place_ns,
            cancel_ns,
        };
        if out.insert(oid, row).is_some() {
            return Err(bad("this oid is on an earlier line too"));
        }
    }
    Ok(out)
}

/// Why one of your orders is not compared.
pub mod reason {
    /// Not in the replayed events: outside the window, or it never
    /// rested (an IOC, or a GTC that filled in full on arrival).
    pub const NOT_IN_WINDOW: &str = "not in window";
    /// Already resting when the window starts: its add is not in the data.
    pub const RESTING_AT_START: &str = "resting at start";
    /// Placed with a priority fee (`insertBefore`); a twin pays none.
    pub const PAID_PRIORITY: &str = "paid priority fee";
    /// Placed by the exchange (TWAP slice or the like), not sent by you.
    pub const NOT_SENT: &str = "placed by the exchange";
    /// Size cut without a trade (reduce-only clip and the like).
    pub const RESIZED: &str = "resized";
    /// Canceled by the matching engine (margin, self-trade, reduce-only
    /// and the like), as the order statuses say.
    pub const SYSTEM_CANCEL: &str = "removed by the exchange";
    /// The oid was added more than once.
    pub const ADDED_TWICE: &str = "added twice";
    /// Added and removed in the same block: a twin joins the last batch of
    /// its block, so it cannot stand in.
    pub const ONE_BLOCK: &str = "lived inside one block";
    /// It crossed on arrival in the data or in the simulator: only the
    /// resting part is in the book data.
    pub const CROSSED: &str = "crossed on arrival";
    /// A twin at the largest `k` would land after the data ends.
    pub const TOO_LATE: &str = "too close to the end of the data";
    /// The send time is not before the block that holds the order: the
    /// clocks disagree, or the time belongs to another order.
    pub const BAD_SEND_TIME: &str = "send time does not fit";
    /// Sent before the first block of the window (or of the diffs): the
    /// block it was sent after is not in the data. Says nothing about
    /// your clock.
    pub const BEFORE_DATA: &str = "sent before the data starts";
    /// Send times were given, but none for this order.
    pub const NO_SEND_TIME: &str = "no send time in your log";
    /// Blocks are missing from the diffs between the send and the add, so
    /// the blocks between them cannot be counted.
    pub const GAP: &str = "blocks missing between send and add";
}

/// One of your orders, and its twin at each `k`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OwnOrder {
    /// Order id.
    pub oid: u64,
    /// `"B"` or `"A"`.
    pub side: &'static str,
    /// Limit price.
    pub px: f64,
    /// Size it came to rest with.
    pub sz: f64,
    /// `"Alo"` (post-only) or `"Gtc"`.
    pub tif: &'static str,
    /// Replay block of its add.
    pub add_block: u64,
    /// Chain height of its add, when the data has heights.
    pub add_height: Option<u64>,
    /// `"filled"`, `"canceled"` or `"live"` at the end of the data.
    pub fate: &'static str,
    /// Size it really traded while resting.
    pub filled: f64,
    /// Replay block of its first real fill.
    pub first_fill_block: Option<u64>,
    /// What a resting order at its exact place in the queue would have
    /// filled while it lived, with the order itself hidden: the real
    /// timing and place, the simulator's fill rules. The gap to
    /// [`Self::filled`] is flow the data shows only because the order was
    /// there; the gap to a twin's fills at the real timing is the cost of
    /// where the simulator places a new order.
    pub exact_filled: f64,
    /// Replay blocks (blocks that touch the coin) after the last block the
    /// node had when you sent it, up to and including its add: the `k`
    /// that would have landed a simulated order in the same block.
    pub lag_blocks: Option<u64>,
    /// The same lag in chain blocks. Counted from the last *chain* block
    /// before the send when a [`ChainClock`] was given
    /// ([`OwnReport::lag_basis`]); otherwise from the last block that
    /// touched the coin, which reads long on a quiet coin.
    pub lag_heights: Option<u64>,
    /// The twin at `k = 1, 2, ...`.
    pub twins: Vec<Twin>,
}

/// A twin's result at one `k`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Twin {
    /// Latency in replay blocks.
    pub k: u64,
    /// Replay block it reached the book.
    pub live_block: u64,
    /// Size it filled while the real order lived (shifted with the twin).
    pub filled: f64,
    /// Replay block of its first fill.
    pub first_fill_block: Option<u64>,
    /// Its state at the end: `"Resting"`, `"Filled"`, `"Canceled"`,
    /// `"Rejected"` (a post-only order that would have crossed) and so on.
    pub status: String,
}

/// Results at one `k`, over the orders compared.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct KSummary {
    /// Latency in replay blocks.
    pub k: u64,
    /// Orders compared.
    pub orders: usize,
    /// Filled in the data and by the twin.
    pub both_filled: usize,
    /// Filled in the data only.
    pub real_only: usize,
    /// Filled by the twin only.
    pub twin_only: usize,
    /// Filled by neither.
    pub neither: usize,
    /// `(both_filled + neither) / orders`: the twin agrees on whether the
    /// order traded. Mostly orders that neither filled, for a quoting
    /// strategy: read it with [`Self::recall`].
    pub agreement: f64,
    /// `both_filled / (both_filled + real_only)`: of the orders that
    /// really traded, the share whose twin traded.
    pub recall: Option<f64>,
    /// `twin_only / (twin_only + neither)`: of the orders that did not
    /// trade, the share whose twin did.
    pub false_fills: Option<f64>,
    /// Size the orders really traded.
    pub real_filled: f64,
    /// Size the twins traded.
    pub twin_filled: f64,
    /// `sum |twin - real|` of traded size over `real_filled` (`None` when
    /// nothing really traded).
    pub size_error: Option<f64>,
    /// Mean of `|twin first fill - real first fill|` in replay blocks,
    /// over orders both filled.
    pub first_fill_error_blocks: Option<f64>,
}

/// What [`own_orders`] found.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct OwnReport {
    /// Your oids given.
    pub given: usize,
    /// Orders compared at every `k`.
    pub compared: usize,
    /// Orders compared whose removal no order status explained (node data
    /// read without `--write-order-statuses` output): taken as your
    /// cancel. A cancel by the exchange among them is compared as if you
    /// had sent it.
    pub cancel_reason_unknown: usize,
    /// Orders not compared, by reason ([`reason`]).
    pub excluded: BTreeMap<&'static str, usize>,
    /// Send times were given, so `k` is a latency fit; otherwise a delay
    /// check where `k = 1` is the real timing.
    pub send_times: bool,
    /// Size the compared orders really traded.
    pub real_filled: f64,
    /// Size the same orders would have traded at their exact places
    /// ([`OwnOrder::exact_filled`]).
    pub exact_filled: f64,
    /// One row per `k`.
    pub by_k: Vec<KSummary>,
    /// The `k` with the smallest size error ([`KSummary::size_error`]);
    /// ties go to the higher agreement, then the smaller `k`. `None` when
    /// none of the orders really traded.
    pub best_k: Option<u64>,
    /// Every `k` that scores the same as [`Self::best_k`]: the data cannot
    /// tell them apart.
    pub tied_k: Vec<u64>,
    /// With send times: orders by measured lag in replay blocks.
    pub lag_blocks: BTreeMap<u64, usize>,
    /// With send times: orders by measured lag in chain blocks.
    pub lag_heights: BTreeMap<u64, usize>,
    /// With send times: the clock a send time was placed by
    /// ([`lag_basis`]). Only [`lag_basis::NODE_WRITE`] counts what you
    /// lived; the other two read short.
    pub lag_basis: Option<&'static str>,
    /// With send times: rows of the send log.
    pub sent_rows: usize,
    /// Rows of the send log whose oid is not among the orders given: with
    /// orders picked by address, an order that never reached this coin's
    /// book in these blocks (rejected, filled in full on arrival, another
    /// coin, outside the window). They are in no other count.
    pub sent_unmatched: usize,
    /// What makes the measured lag or the fitted `k` doubtful.
    pub warnings: Vec<String>,
    /// The orders compared, in order of their add.
    pub orders: Vec<OwnOrder>,
}

impl OwnReport {
    /// A plain-text summary with no oid, price or address in it.
    #[must_use]
    pub fn to_text(&self) -> String {
        use std::fmt::Write;
        let mut s = String::new();
        let _ = writeln!(
            s,
            "orders given: {}  compared: {}  ({})",
            self.given,
            self.compared,
            if self.send_times {
                "send times given: k is your latency in blocks"
            } else {
                "no send times: k = 1 is the real timing, larger k delays the twin"
            }
        );
        if self.cancel_reason_unknown > 0 {
            let _ = writeln!(
                s,
                "  compared with no order status for their cancel (taken as yours): {}",
                self.cancel_reason_unknown
            );
        }
        for (r, n) in &self.excluded {
            let _ = writeln!(s, "  not compared, {r}: {n}");
        }
        if self.send_times {
            let _ = writeln!(
                s,
                "send-log rows: {}  with none of the given orders: {} (an order that never \
                 reached this coin's book in these blocks: rejected, filled in full on arrival, \
                 another coin, outside the window)",
                self.sent_rows, self.sent_unmatched
            );
        }
        if let Some(b) = self.lag_basis {
            let _ = writeln!(s, "send times placed by: {b}");
        }
        if !self.lag_blocks.is_empty() {
            let _ = writeln!(s, "measured lag (replay blocks: orders):");
            for (k, n) in &self.lag_blocks {
                let _ = writeln!(s, "  {k}: {n}");
            }
            let _ = writeln!(s, "measured lag (chain blocks: orders):");
            for (k, n) in &self.lag_heights {
                let _ = writeln!(s, "  {k}: {n}");
            }
        }
        let _ = writeln!(
            s,
            "traded {:.4} in the data; {:.4} at the orders' exact queue places (the rest is flow \
             history shows only because your order was there)",
            self.real_filled, self.exact_filled
        );
        let _ = writeln!(
            s,
            "\n  k  recall  false fills  agree  both  real-only  twin-only  neither  twin size  size err  first-fill err"
        );
        for r in &self.by_k {
            let _ = writeln!(
                s,
                "{:>3}  {:>6}  {:>11}  {:>5.1}%  {:>4}  {:>9}  {:>9}  {:>7}  {:>9.4}  {:>8}  {:>14}",
                r.k,
                pct(r.recall),
                pct(r.false_fills),
                100.0 * r.agreement,
                r.both_filled,
                r.real_only,
                r.twin_only,
                r.neither,
                r.twin_filled,
                pct(r.size_error),
                r.first_fill_error_blocks
                    .map_or_else(|| "-".to_owned(), |e| format!("{e:.2} blk")),
            );
        }
        let _ = writeln!(
            s,
            "  (both / real-only / twin-only / neither: orders that the real order and its twin \
             both, only one, or neither filled; agree = both + neither; docs/own-orders.md)"
        );
        if self.by_k.iter().all(|r| r.both_filled + r.real_only == 0) {
            let _ = writeln!(
                s,
                "none of these orders traded in the data, so there is no fill to compare and no best k"
            );
        }
        if let Some(k) = self.best_k {
            let _ = write!(s, "\nbest k: {k}");
            if self.tied_k.len() > 1 {
                let t: Vec<String> = self.tied_k.iter().map(u64::to_string).collect();
                let _ = write!(
                    s,
                    " (tied: {}; the data cannot tell them apart)",
                    t.join(", ")
                );
            }
            let _ = writeln!(s);
        }
        for w in &self.warnings {
            let _ = writeln!(s, "warning: {w}");
        }
        s
    }
}

/// The clock behind [`OwnReport::lag_blocks`].
pub mod lag_basis {
    /// When the node wrote each chain block (`local_time`), over every
    /// chain block.
    pub const NODE_WRITE: &str = "node write time";
    /// Each chain block's own stamp, over every chain block: the node was
    /// catching up, or the lines carry no write time. Reads short.
    pub const BLOCK_TIME: &str = "block time";
    /// The stamps of the blocks that touch the coin: no chain clock was
    /// given. The replay lag reads short and the chain lag long.
    pub const COIN_BLOCKS: &str = "block time, the coin's blocks only";
}

/// Settings for [`own_orders`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnConfig {
    /// Largest `k` tried; `k` runs from 1.
    pub max_k: u64,
}

impl Default for OwnConfig {
    fn default() -> Self {
        Self { max_k: 6 }
    }
}

/// Why `oid` cannot be held out, from the events of the window.
fn reasons<S: BuildHasher>(
    start: &Book,
    events: &[Event],
    blocks: &[u64],
    oids: &HashSet<u64, S>,
    unknown: &mut FxHashSet<u64>,
) -> FxHashMap<u64, &'static str> {
    let mut adds: FxHashMap<u64, (u32, u64)> = FxHashMap::default();
    let mut why: FxHashMap<u64, &'static str> = FxHashMap::default();
    let mut seen: FxHashSet<u64> = FxHashSet::default();
    for (i, e) in events.iter().enumerate() {
        if !oids.contains(&e.oid) {
            continue;
        }
        seen.insert(e.oid);
        match e.kind {
            EventKind::Add { insert_before, .. } => {
                let n = adds.entry(e.oid).or_insert((0, blocks[i]));
                n.0 += 1;
                if n.0 > 1 || start.contains(e.oid) {
                    why.insert(e.oid, reason::ADDED_TWICE);
                } else if insert_before.is_some() {
                    why.insert(e.oid, reason::PAID_PRIORITY);
                } else if !matches!(e.class, Class::Maker | Class::Taker) {
                    why.insert(e.oid, reason::NOT_SENT);
                }
            }
            EventKind::Resize { .. } => {
                why.entry(e.oid).or_insert(reason::RESIZED);
            }
            EventKind::Remove {
                reason: RemoveReason::SystemCancel(_),
            } => {
                why.entry(e.oid).or_insert(reason::SYSTEM_CANCEL);
            }
            EventKind::Remove { reason } => {
                if reason == RemoveReason::Unknown {
                    unknown.insert(e.oid);
                }
                if adds.get(&e.oid).is_some_and(|&(_, b)| b == blocks[i]) {
                    why.entry(e.oid).or_insert(reason::ONE_BLOCK);
                }
            }
            EventKind::Fill { .. } => {}
        }
    }
    for &o in oids {
        if !seen.contains(&o) {
            why.insert(o, reason::NOT_IN_WINDOW);
        } else if !adds.contains_key(&o) {
            why.insert(o, reason::RESTING_AT_START);
        }
    }
    why
}

/// Where one order's twin lands at one `k`, and where its cancel lands.
#[derive(Clone, Copy, Debug)]
struct Plan {
    oid: u64,
    live: u64,
    cancel: Option<u64>,
    /// Last block whose fills count, inclusive (filled orders).
    count_to: Option<u64>,
}

/// Replay your orders `oids` as twins at `k = 1..=cfg.max_k` and compare.
///
/// `window` must have passed reconciliation; `scale` is the coin's, for
/// the sizes and prices in the report. `sent` holds your send times by
/// oid; pass an empty map without them. `paid_takers` are the block times
/// of blocks where a taker paid a priority fee
/// (`NodeData::paid_taker_blocks`), as for [`Simulator::with_paid_takers`].
/// When multiple heights share a timestamp, use [`own_orders_with_paid_heights`]
/// to keep the payment on its own block.
///
/// With send times, pass `clock`, built from the same raw diffs
/// ([`crate::order_latency::Scan::chain_clock`]); without it the lag reads
/// short and the report says so ([`OwnReport::warnings`]).
///
/// # Errors
///
/// [`ReplayError`] if the replay fails.
pub fn own_orders<S: BuildHasher, T: BuildHasher>(
    window: Reconciled<'_>,
    scale: Scale,
    oids: &HashSet<u64, S>,
    sent: &HashMap<u64, Sent, T>,
    clock: Option<&ChainClock>,
    paid_takers: Option<&[u64]>,
    cfg: OwnConfig,
) -> Result<OwnReport, ReplayError> {
    let replay = window.into_replay();
    let rcfg = replay.config();
    own_orders_unverified(
        replay.book(),
        replay.events(),
        rcfg,
        scale,
        oids,
        sent,
        clock,
        paid_takers,
        cfg,
    )
}

/// Like [`own_orders`], with paid taker blocks identified by the heights
/// from [`crate::node::NodeReader::read_with_paid_heights`] instead of times.
/// Pass `None` for unknown payment information.
///
/// # Errors
///
/// [`ReplayError`] if the replay fails.
pub fn own_orders_with_paid_heights<S: BuildHasher, T: BuildHasher>(
    window: Reconciled<'_>,
    scale: Scale,
    oids: &HashSet<u64, S>,
    sent: &HashMap<u64, Sent, T>,
    clock: Option<&ChainClock>,
    paid_heights: Option<&[u64]>,
    cfg: OwnConfig,
) -> Result<OwnReport, ReplayError> {
    let replay = window.into_replay();
    let rcfg = replay.config();
    own_orders_unverified_with_paid_heights(
        replay.book(),
        replay.events(),
        rcfg,
        scale,
        oids,
        sent,
        clock,
        paid_heights,
        cfg,
    )
}

/// [`own_orders`] on a start book and events nobody checked here: for
/// callers that verified the window themselves (the Python bindings do on
/// load) and for hand-built events in tests. Results on unchecked data
/// are only as good as the data.
///
/// # Errors
///
/// [`ReplayError`] if the replay fails.
#[allow(clippy::too_many_arguments)] // the arguments of `own_orders`, unpacked
pub fn own_orders_unverified<S: BuildHasher, T: BuildHasher>(
    start: &Book,
    events: &[Event],
    rcfg: crate::replay::ReplayConfig,
    scale: Scale,
    oids: &HashSet<u64, S>,
    sent: &HashMap<u64, Sent, T>,
    clock: Option<&ChainClock>,
    paid_takers: Option<&[u64]>,
    cfg: OwnConfig,
) -> Result<OwnReport, ReplayError> {
    compare(
        start,
        events,
        rcfg,
        scale,
        oids,
        sent,
        clock,
        paid_takers.map(Paid::Times),
        cfg,
    )
}

/// Like [`own_orders_unverified`], using the heights described in
/// [`own_orders_with_paid_heights`] instead of timestamps.
///
/// # Errors
///
/// [`ReplayError`] if the replay fails.
#[allow(clippy::too_many_arguments)] // the arguments of `own_orders`, unpacked
pub fn own_orders_unverified_with_paid_heights<S: BuildHasher, T: BuildHasher>(
    start: &Book,
    events: &[Event],
    rcfg: crate::replay::ReplayConfig,
    scale: Scale,
    oids: &HashSet<u64, S>,
    sent: &HashMap<u64, Sent, T>,
    clock: Option<&ChainClock>,
    paid_heights: Option<&[u64]>,
    cfg: OwnConfig,
) -> Result<OwnReport, ReplayError> {
    compare(
        start,
        events,
        rcfg,
        scale,
        oids,
        sent,
        clock,
        paid_heights.map(Paid::Heights),
        cfg,
    )
}

#[derive(Clone, Copy)]
enum Paid<'a> {
    Times(&'a [u64]),
    Heights(&'a [u64]),
}

#[allow(clippy::too_many_arguments)] // the arguments of `own_orders`, unpacked
fn compare<S: BuildHasher, T: BuildHasher>(
    start: &Book,
    events: &[Event],
    rcfg: crate::replay::ReplayConfig,
    scale: Scale,
    oids: &HashSet<u64, S>,
    sent: &HashMap<u64, Sent, T>,
    clock: Option<&ChainClock>,
    paid_takers: Option<Paid<'_>>,
    cfg: OwnConfig,
) -> Result<OwnReport, ReplayError> {
    let start = start.clone();
    let blocks = block_of_events(events);
    let n_blocks = blocks.last().map_or(0, |b| b + 1);
    let (block_ts, block_h) = block_times(events, &blocks, n_blocks);
    let mut report = OwnReport {
        given: oids.len(),
        send_times: !sent.is_empty(),
        ..OwnReport::default()
    };
    let when = When::new(clock, block_ts, &block_h);
    note_send_log(&mut report, &when, sent, oids);
    let mut unknown = FxHashSet::default();
    let why = reasons(&start, events, &blocks, oids, &mut unknown);
    let mut keep: FxHashSet<u64> = oids
        .iter()
        .filter(|o| !why.contains_key(o))
        .copied()
        .collect();
    for r in why.values() {
        *report.excluded.entry(r).or_default() += 1;
    }
    let truth = truths(&start, events, &blocks, &keep)
        .map_err(|err| ReplayError::Book { seq: u64::MAX, err })?;
    let exact = exact_place(&start, events, &blocks, &keep)
        .map_err(|err| ReplayError::Book { seq: u64::MAX, err })?;
    let (lag, bad_time) = if report.send_times {
        measure_lag(&keep, &truth, sent, &when, &block_h)
    } else {
        (FxHashMap::default(), Vec::new())
    };
    let with_time = keep.iter().filter(|o| sent.contains_key(o)).count();
    set_apart(&mut report, &mut keep, bad_time, &when, clock, with_time);
    let planner = Planner {
        lag: &lag,
        sent,
        when: &when,
        send_times: report.send_times,
    };
    let plan_for = |oid: u64, t: &Truth, k: u64| planner.plan(oid, t, k);
    // Orders whose twin lands inside the data at every k.
    let mut too_late = Vec::new();
    for &oid in &keep {
        if plan_for(oid, &truth[&oid], cfg.max_k.max(1)).live >= n_blocks {
            too_late.push(oid);
        }
    }
    for oid in too_late {
        keep.remove(&oid);
        *report.excluded.entry(reason::TOO_LATE).or_default() += 1;
    }
    let mut order: Vec<u64> = keep.iter().copied().collect();
    order.sort_unstable_by_key(|o| (truth[o].add_block, *o));
    let mut rows: Vec<OwnOrder> = order
        .iter()
        .map(|&oid| {
            let ex = exact.get(&oid).copied().unwrap_or(0);
            new_row(
                oid,
                &truth[&oid],
                scale,
                &block_h,
                ex,
                lag.get(&oid).copied(),
            )
        })
        .collect();
    let mut crossed: FxHashSet<u64> = FxHashSet::default();
    // An order that crosses at any k is excluded at every k, so keep the
    // lot errors until the last replay has picked the comparison set.
    let mut errors = Vec::new();
    for k in 1..=cfg.max_k.max(1) {
        let plans: Vec<Plan> = order.iter().map(|&o| plan_for(o, &truth[&o], k)).collect();
        // Even with no eligible orders the replay must validate the tape.
        // All further empty runs would repeat the very same checks.
        let got = if k == 1 || !plans.is_empty() {
            run_twins(&start, events, rcfg, &truth, &plans, paid_takers)?
        } else {
            Vec::new()
        };
        let mut at_k = Vec::with_capacity(order.len());
        for (row, (p, g)) in rows.iter_mut().zip(plans.iter().zip(got)) {
            if g.crossed {
                crossed.insert(p.oid);
            }
            at_k.push(g.filled.abs_diff(truth[&p.oid].filled));
            row.twins.push(Twin {
                k,
                live_block: p.live,
                filled: sz_f64(g.filled, scale),
                first_fill_block: g.first,
                status: format!("{:?}", g.status),
            });
        }
        errors.push(at_k);
    }
    if !crossed.is_empty() {
        rows.retain(|r| !crossed.contains(&r.oid));
        *report.excluded.entry(reason::CROSSED).or_default() += crossed.len();
    }
    let real_lots = rows.iter().map(|r| u128::from(truth[&r.oid].filled)).sum();
    let errors = compared_errors(&order, &crossed, errors);
    report.by_k = summarize(&rows, real_lots, &errors);
    (report.best_k, report.tied_k) = best(&report.by_k, &errors);
    finish(&mut report, rows, &unknown);
    Ok(report)
}

/// Places a send time among the replay's blocks.
struct When<'a> {
    /// Every chain block, and the height of each replay block; `None`
    /// without a clock, or on data without heights.
    chain: Option<(&'a ChainClock, Vec<u64>)>,
    /// Stamp of each replay block.
    block_ts: Vec<u64>,
}

impl<'a> When<'a> {
    fn new(clock: Option<&'a ChainClock>, block_ts: Vec<u64>, block_h: &[Option<u64>]) -> Self {
        let heights: Option<Vec<u64>> = block_h.iter().copied().collect();
        Self {
            chain: clock.zip(heights),
            block_ts,
        }
    }

    fn basis(&self) -> &'static str {
        match &self.chain {
            Some((c, _)) if c.basis() == Basis::NodeWrite => lag_basis::NODE_WRITE,
            Some(_) => lag_basis::BLOCK_TIME,
            None => lag_basis::COIN_BLOCKS,
        }
    }

    /// The last replay block the node had at `ns`, and the height of the
    /// last chain block it had (with a clock). `None`: `ns` is before the
    /// first replay block.
    fn seen(&self, ns: u64) -> Option<(u64, Option<u64>)> {
        let last = |n: usize| n.checked_sub(1).and_then(|b| u64::try_from(b).ok());
        match &self.chain {
            Some((c, heights)) => {
                let h = c.seen_height(ns)?;
                last(heights.partition_point(|&x| x <= h)).map(|b| (b, Some(h)))
            }
            None => last(self.block_ts.partition_point(|&t| t <= ns)).map(|b| (b, None)),
        }
    }
}

/// Per order with a usable send time: the replay block it was sent after
/// and its lag in chain blocks; and the orders set apart, with the reason.
#[allow(clippy::type_complexity)]
fn measure_lag<T: BuildHasher>(
    keep: &FxHashSet<u64>,
    truth: &FxHashMap<u64, Truth>,
    sent: &HashMap<u64, Sent, T>,
    when: &When<'_>,
    block_h: &[Option<u64>],
) -> (FxHashMap<u64, (u64, Option<u64>)>, Vec<(u64, &'static str)>) {
    let mut lag = FxHashMap::default();
    let mut bad = Vec::new();
    for &oid in keep {
        let t = &truth[&oid];
        let Some(s) = sent.get(&oid) else {
            bad.push((oid, reason::NO_SEND_TIME));
            continue;
        };
        let add_h = block_h[ix(t.add_block)];
        match when.seen(s.place_ns) {
            Some((sb, seen_h)) if sb < t.add_block => {
                // With a clock: from the last chain block before the send.
                // Without: from the last block that touched the coin.
                let from = seen_h.or(block_h[ix(sb)]);
                if let (Some((c, _)), Some(a), Some(b)) = (&when.chain, from, add_h) {
                    if c.gap_between(a, b) {
                        bad.push((oid, reason::GAP));
                        continue;
                    }
                }
                let hb = match (from, add_h) {
                    (Some(a), Some(b)) => b.checked_sub(a),
                    _ => None,
                };
                lag.insert(oid, (sb, hb));
            }
            None => bad.push((oid, reason::BEFORE_DATA)),
            Some(_) => bad.push((oid, reason::BAD_SEND_TIME)),
        }
    }
    (lag, bad)
}

/// Drop the orders whose send time cannot be used, count them by reason
/// and note what that says about the clock.
fn set_apart(
    report: &mut OwnReport,
    keep: &mut FxHashSet<u64>,
    bad_time: Vec<(u64, &'static str)>,
    when: &When<'_>,
    clock: Option<&ChainClock>,
    with_time: usize,
) {
    let mut misfit = 0usize;
    for (oid, why) in bad_time {
        keep.remove(&oid);
        misfit += usize::from(why == reason::BAD_SEND_TIME);
        *report.excluded.entry(why).or_default() += 1;
    }
    if report.send_times {
        report
            .warnings
            .extend(lag_warnings(when, clock, misfit, with_time));
    }
}

/// What the send log itself says before any order is placed: its size, the
/// rows that match no order given, and a unit that is not ns.
fn note_send_log<S: BuildHasher, T: BuildHasher>(
    report: &mut OwnReport,
    when: &When<'_>,
    sent: &HashMap<u64, Sent, T>,
    oids: &HashSet<u64, S>,
) {
    if !report.send_times {
        return;
    }
    report.lag_basis = Some(when.basis());
    report.sent_rows = sent.len();
    report.sent_unmatched = sent.keys().filter(|o| !oids.contains(o)).count();
    let times = sent.values().map(|s| s.place_ns).collect();
    if let Some(unit) = crate::order_latency::unit_of(times) {
        report.warnings.push(format!(
            "the send times look like {unit} since the epoch, not nanoseconds: nothing is \
             converted, so every order falls before the data (\"{}\"). Multiply them out \
             and run again",
            reason::BEFORE_DATA
        ));
    }
}

/// What makes the measured lag doubtful.
#[allow(clippy::cast_precision_loss)] // counts far below 2^52
fn lag_warnings(
    when: &When<'_>,
    clock: Option<&ChainClock>,
    misfit: usize,
    with_time: usize,
) -> Vec<String> {
    let mut w = Vec::new();
    match when.basis() {
        lag_basis::COIN_BLOCKS => w.push(
            "send times were placed by the stamps of the blocks that touch the coin (no chain \
             clock: the raw diffs were not given, or the data has no block heights). A block is \
             stamped a few blocks before a node has it, so the measured lag and the best k read \
             short, and the chain-block lag is counted from the last block that touched the \
             coin, so it reads long on a quiet coin"
                .to_owned(),
        ),
        lag_basis::BLOCK_TIME => w.push(
            if clock.is_some_and(ChainClock::fell_back) {
                "the node wrote these files while catching up, so its write times say nothing \
                 about when a live node had each block; send times were placed by block stamps. \
                 A block is stamped a few blocks before a node has it, so the measured lag and \
                 the best k read short"
            } else {
                "the diffs carry no node write times, so send times were placed by block \
                 stamps. A block is stamped a few blocks before a node has it, so the measured \
                 lag and the best k read short"
            }
            .to_owned(),
        ),
        _ => {}
    }
    // A clock a few blocks fast pushes only the shortest lags past their
    // block, so a small share already tells; one stray row in a large log
    // does not.
    if misfit >= 3 && misfit * 100 >= with_time {
        w.push(format!(
            "{misfit} of {with_time} send times are not before the block that holds the order \
             (\"{}\"): your clock is ahead of the node's, or the times are in another unit or \
             belong to other orders. The lag of the rest is probably short too; measure the \
             offset with `hyperghost order-latency` and correct the log",
            reason::BAD_SEND_TIME
        ));
    }
    w
}

/// Where each twin lands at each `k`.
struct Planner<'a, T> {
    lag: &'a FxHashMap<u64, (u64, Option<u64>)>,
    sent: &'a HashMap<u64, Sent, T>,
    when: &'a When<'a>,
    send_times: bool,
}

impl<T: BuildHasher> Planner<'_, T> {
    fn plan(&self, oid: u64, t: &Truth, k: u64) -> Plan {
        let live = match self.lag.get(&oid) {
            Some(&(sb, _)) => sb + k,
            None => t.add_block + k - 1,
        };
        let shift = i128::from(live) - i128::from(t.add_block);
        let shifted = |b: u64| u64::try_from(i128::from(b) + shift).unwrap_or(0);
        let cancel = match (t.fate, t.end_block) {
            (Fate::Canceled, Some(c)) => {
                let at = match self
                    .sent
                    .get(&oid)
                    .and_then(|s| s.cancel_ns)
                    .and_then(|ns| self.when.seen(ns))
                {
                    Some((cb, _)) if self.send_times => cb + k,
                    _ => shifted(c),
                };
                Some(at.max(live))
            }
            _ => None,
        };
        // A filled order was never canceled: its twin may fill through the
        // real fill's block, and as many blocks past it as it landed late.
        let count_to = match (t.fate, t.end_block) {
            (Fate::Filled, Some(c)) => Some(shifted(c).max(c)),
            _ => None,
        };
        Plan {
            oid,
            live,
            cancel,
            count_to,
        }
    }
}

/// Time and height of each block.
fn block_times(events: &[Event], blocks: &[u64], n_blocks: u64) -> (Vec<u64>, Vec<Option<u64>>) {
    let mut ts = vec![0u64; ix(n_blocks)];
    let mut h: Vec<Option<u64>> = vec![None; ts.len()];
    for (i, e) in events.iter().enumerate() {
        if i == 0 || blocks[i] != blocks[i - 1] {
            ts[ix(blocks[i])] = e.ts_ns;
            h[ix(blocks[i])] = e.block;
        }
    }
    (ts, h)
}

/// The report row of one order, before its twins.
fn new_row(
    oid: u64,
    t: &Truth,
    scale: Scale,
    block_h: &[Option<u64>],
    exact: u64,
    lag: Option<(u64, Option<u64>)>,
) -> OwnOrder {
    OwnOrder {
        oid,
        side: if t.side == Side::Bid { "B" } else { "A" },
        px: px_f64(t.px.0, scale),
        sz: sz_f64(t.sz.0, scale),
        tif: if t.tif == Tif::Alo { "Alo" } else { "Gtc" },
        add_block: t.add_block,
        add_height: block_h[ix(t.add_block)],
        fate: match t.fate {
            Fate::Filled => "filled",
            Fate::Canceled => "canceled",
            Fate::Live => "live",
        },
        filled: sz_f64(t.filled, scale),
        first_fill_block: t.first_fill_block,
        exact_filled: sz_f64(exact, scale),
        lag_blocks: lag.map(|(sb, _)| t.add_block - sb),
        lag_heights: lag.and_then(|(_, h)| h),
        twins: Vec::new(),
    }
}

/// Lag histograms, totals and the rows.
fn finish(report: &mut OwnReport, rows: Vec<OwnOrder>, unknown: &FxHashSet<u64>) {
    for r in &rows {
        if let Some(l) = r.lag_blocks {
            *report.lag_blocks.entry(l).or_default() += 1;
        }
        if let Some(l) = r.lag_heights {
            *report.lag_heights.entry(l).or_default() += 1;
        }
    }
    report.cancel_reason_unknown = rows.iter().filter(|r| unknown.contains(&r.oid)).count();
    report.real_filled = rows.iter().map(|r| r.filled).sum();
    report.exact_filled = rows.iter().map(|r| r.exact_filled).sum();
    report.compared = rows.len();
    report.orders = rows;
}

/// Only errors for orders that stayed in the sample count toward a fit.
fn compared_errors(order: &[u64], crossed: &FxHashSet<u64>, errors: Vec<Vec<u64>>) -> Vec<u128> {
    let keep: Vec<bool> = order.iter().map(|oid| !crossed.contains(oid)).collect();
    errors
        .into_iter()
        .map(|at_k| {
            at_k.into_iter()
                .zip(&keep)
                .filter(|(_, include)| **include)
                .map(|(err, _)| u128::from(err))
                .sum()
        })
        .collect()
}

/// One summary per `k` over the compared orders.
#[allow(clippy::cast_precision_loss)] // counts far below 2^52
fn summarize(rows: &[OwnOrder], real_lots: u128, errors: &[u128]) -> Vec<KSummary> {
    (1u64..)
        .zip(errors)
        .enumerate()
        .map(|(ki, (k, &abs_err))| {
            let mut s = KSummary {
                k,
                ..KSummary::default()
            };
            let (mut ff_err, mut ff_n) = (0.0, 0usize);
            for r in rows {
                let tw = &r.twins[ki];
                s.orders += 1;
                s.real_filled += r.filled;
                s.twin_filled += tw.filled;
                match (r.filled > 0.0, tw.filled > 0.0) {
                    (true, true) => {
                        s.both_filled += 1;
                        if let (Some(a), Some(b)) = (r.first_fill_block, tw.first_fill_block) {
                            ff_err += a.abs_diff(b) as f64;
                            ff_n += 1;
                        }
                    }
                    (true, false) => s.real_only += 1,
                    (false, true) => s.twin_only += 1,
                    (false, false) => s.neither += 1,
                }
            }
            let share = |a: usize, b: usize| (a + b > 0).then(|| a as f64 / (a + b) as f64);
            s.recall = share(s.both_filled, s.real_only);
            s.false_fills = share(s.twin_only, s.neither);
            if s.orders > 0 {
                s.agreement = (s.both_filled + s.neither) as f64 / s.orders as f64;
            }
            s.size_error = (real_lots > 0).then_some(abs_err as f64 / real_lots as f64);
            s.first_fill_error_blocks = (ff_n > 0).then_some(ff_err / ff_n as f64);
            s
        })
        .collect()
}

/// The best `k` ([`OwnReport::best_k`]) and every `k` tied with it.
fn best(by_k: &[KSummary], errors: &[u128]) -> (Option<u64>, Vec<u64>) {
    // Every k has the same denominator. Compare the integer numerators
    // and disagreement counts before rounding either ratio for display.
    let scores = by_k.iter().zip(errors).filter_map(|(s, &err)| {
        s.size_error
            .map(|_| ((err, s.real_only + s.twin_only), s.k))
    });
    let Some((score, k)) = scores.clone().min() else {
        return (None, Vec::new());
    };
    let tied = scores
        .filter(|(s, _)| *s == score)
        .map(|(_, k)| k)
        .collect();
    (Some(k), tied)
}

/// A block index as a vector index.
fn ix(b: u64) -> usize {
    usize::try_from(b).unwrap_or(usize::MAX)
}

fn pct(x: Option<f64>) -> String {
    x.map_or_else(|| "-".to_owned(), |e| format!("{:.1}%", 100.0 * e))
}

#[allow(clippy::cast_precision_loss)]
fn sz_f64(lots: u64, scale: Scale) -> f64 {
    lots as f64 / 10f64.powi(i32::try_from(scale.sz_decimals).unwrap_or(0))
}

#[allow(clippy::cast_precision_loss)]
fn px_f64(px: i64, scale: Scale) -> f64 {
    px as f64 / 10f64.powi(i32::try_from(scale.px_decimals).unwrap_or(0))
}

#[derive(Clone, Copy, Debug)]
struct Got {
    status: Status,
    filled: u64,
    first: Option<u64>,
    crossed: bool,
}

/// One simulator for all twins at one `k`: each lands where its plan says
/// (a simulator at latency 1 submitting after the block before), hides its
/// own order, and is canceled where the plan says. With [`Flow::PerOrder`]
/// the twins never interact, so this equals one run per order.
fn run_twins(
    start: &Book,
    events: &[Event],
    rcfg: crate::replay::ReplayConfig,
    truth: &FxHashMap<u64, Truth>,
    plans: &[Plan],
    paid_takers: Option<Paid<'_>>,
) -> Result<Vec<Got>, ReplayError> {
    let mut submit_at: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
    let mut cancel_at: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
    for (i, p) in plans.iter().enumerate() {
        submit_at.entry(p.live).or_default().push(i);
        if let Some(c) = p.cancel {
            cancel_at.entry(c).or_default().push(i);
        }
    }
    let mut sim = Simulator::unverified(
        crate::replay::Replay::new(start.clone(), events, rcfg),
        SimConfig {
            flow: Flow::PerOrder,
            ..SimConfig::default()
        },
    );
    sim = match paid_takers {
        Some(Paid::Times(times)) => sim.with_paid_takers(times.iter().copied()),
        Some(Paid::Heights(heights)) => sim.with_paid_taker_heights(heights.iter().copied()),
        None => sim,
    };
    let mut ids: Vec<Option<OrderId>> = vec![None; plans.len()];
    let mut stopping: Vec<OrderId> = Vec::new();
    loop {
        let next = sim.replay().blocks_done();
        if let Some(list) = submit_at.get(&next) {
            for &i in list {
                let t = &truth[&plans[i].oid];
                ids[i] = Some(sim.submit_replacing(plans[i].oid, t.side, t.px, t.sz, t.tif));
            }
        }
        if let Some(list) = cancel_at.get(&next) {
            stopping.extend(list.iter().filter_map(|&i| ids[i]));
        }
        stopping.retain(|&id| matches!(sim.order(id).status, Status::Resting | Status::Pending));
        for &id in &stopping {
            sim.cancel(id);
        }
        match sim.step() {
            None => break,
            Some(r) => {
                r?;
            }
        }
    }
    let index: FxHashMap<OrderId, usize> = ids
        .iter()
        .enumerate()
        .filter_map(|(i, id)| id.map(|id| (id, i)))
        .collect();
    let mut out: Vec<Got> = ids
        .iter()
        .map(|id| Got {
            status: id.map_or(Status::Pending, |id| sim.order(id).status),
            filled: 0,
            first: None,
            crossed: false,
        })
        .collect();
    for f in sim.fills() {
        let Some(&i) = index.get(&f.id) else { continue };
        let g = &mut out[i];
        if f.liquidity == Liquidity::Taker {
            g.crossed = true;
        }
        if plans[i].count_to.is_none_or(|last| f.block <= last) {
            g.filled += f.sz.0;
            g.first.get_or_insert(f.block);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_lot_errors_tie_even_at_a_decimal_scale() {
        use crate::num::{Px, Sz};
        let add = |n| EventKind::Add {
            sz: Sz(n),
            insert_before: None,
        };
        let fill = |before, after| EventKind::Fill {
            before: Sz(before),
            after: Sz(after),
        };
        let event = |seq, ts_ns, oid, class, kind| Event {
            seq,
            ts_ns,
            oid,
            class,
            kind,
            block: None,
            side: Side::Bid,
            px: Px(if oid == 2 { 99 } else { 100 }),
        };
        // The real order fills two lots. Its shifted cancels let k=2
        // see one lot of later trading and k=3 see three.
        let events = [
            event(0, 10, 1, Class::Maker, add(4)),
            event(1, 20, 1, Class::Taker, fill(4, 2)),
            event(2, 30, 2, Class::Maker, add(1)),
            event(3, 40, 3, Class::Maker, add(4)),
            event(
                4,
                40,
                1,
                Class::Cancel,
                EventKind::Remove {
                    reason: RemoveReason::Cancel,
                },
            ),
            event(5, 40, 3, Class::Taker, fill(4, 3)),
            event(6, 50, 3, Class::Taker, fill(3, 1)),
        ];
        let report = own_orders_unverified(
            &Book::default(),
            &events,
            crate::replay::ReplayConfig::default(),
            Scale::perp(1),
            &HashSet::from([1]),
            &FxHashMap::default(),
            None,
            None,
            OwnConfig { max_k: 3 },
        )
        .unwrap();
        assert_eq!(report.by_k[1].size_error, Some(0.5));
        assert_eq!(report.by_k[2].size_error, Some(0.5));
        assert_eq!(report.best_k, Some(2));
        assert_eq!(report.tied_k, [2, 3]);
    }

    #[test]
    fn send_times_parse_with_header_comments_and_empty_cancel() {
        let csv = "oid,sent_ns,cancel_sent_ns\n# mine\n5,100,\n6,200,300\n";
        let m = read_sent(csv.as_bytes()).unwrap();
        assert_eq!(
            m[&5],
            Sent {
                place_ns: 100,
                cancel_ns: None
            }
        );
        assert_eq!(
            m[&6],
            Sent {
                place_ns: 200,
                cancel_ns: Some(300)
            }
        );
        assert!(read_sent("x\n7,abc\n".as_bytes()).is_err());
    }

    #[test]
    fn send_times_distinguish_acknowledgments_from_cancels() {
        let log = "oid,sent_ns,ack_ns,cancel_sent_ns\n5,100,120,250\n6,200,210,\n";
        let sent = read_sent(log.as_bytes()).unwrap();
        assert_eq!(sent[&5].cancel_ns, Some(250));
        assert_eq!(sent[&6].cancel_ns, None);
        let log = "# strategy\n\nsent_ns,oid,ack_ns\n100,5,120\n";
        let sent = read_sent(log.as_bytes()).unwrap();
        assert_eq!(sent[&5].place_ns, 100);
        assert_eq!(sent[&5].cancel_ns, None);
        assert!(read_sent("oid,sent_ns,SENT_NS\n5,100,200\n".as_bytes()).is_err());
        // Without either column the header is the error, even with no rows.
        for header in ["oid,ack_ns\n", "sent_ns,ack_ns\n"] {
            let e = read_sent(header.as_bytes()).unwrap_err();
            assert!(e.contains("expected oid and sent_ns columns"), "{e}");
        }
    }

    /// A spreadsheet saves "CSV UTF-8" with a byte-order mark before the
    /// first field. A first line that starts with it and then a digit is
    /// an order, not a header to skip.
    #[test]
    fn a_byte_order_mark_does_not_hide_the_first_send_time() {
        let m = read_sent("\u{feff}5,100\n6,200,300\n".as_bytes()).unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(
            m[&5],
            Sent {
                place_ns: 100,
                cancel_ns: None
            }
        );
        let m = read_sent("\u{feff}oid,sent_ns\n5,100\n".as_bytes()).unwrap();
        assert_eq!(m.len(), 1);
        // On a later line it is still damage.
        assert!(read_sent("5,100\n\u{feff}6,200\n".as_bytes()).is_err());
    }

    #[test]
    fn export_oids_come_from_any_depth_and_only_the_coin() {
        let j = r#"[{"coin":"SOL","oid":1,"px":"1"},
                    {"order":{"coin":"SOL","oid":2},"status":"filled"},
                    {"coin":"ETH","oid":3}]"#;
        let s = oids_in_export(j, "SOL").unwrap();
        assert_eq!(s, [1, 2].into_iter().collect());
    }

    #[test]
    fn users_are_matched_without_case() {
        let l = r#"{"block_number":1,"events":[{"user":"0xAB","oid":7,"coin":"SOL","side":"B","px":"1","raw_book_diff":"remove"},{"user":"0xcd","oid":8,"coin":"SOL","side":"B","px":"1","raw_book_diff":"remove"}]}"#;
        let s = oids_of_users(l.as_bytes(), "SOL", &["0xab".to_owned()], None, None).unwrap();
        assert!(
            oids_of_users(l.as_bytes(), "SOL", &["0xab".to_owned()], Some(2), None)
                .unwrap()
                .is_empty()
        );
        assert_eq!(s, [7].into_iter().collect());
    }

    #[test]
    fn a_cut_off_last_diffs_line_is_skipped_and_other_bad_lines_are_errors() {
        let l = r#"{"block_number":1,"events":[{"user":"0xab","oid":7,"coin":"SOL","side":"B","px":"1","raw_book_diff":"remove"}]}"#;
        let cut = r#"{"local_time":"2026-12-16T19:28:19.5","block_num"#;
        let run =
            |text: String| oids_of_users(text.as_bytes(), "SOL", &["0xab".to_owned()], None, None);
        assert_eq!(
            run(format!("{l}\n{cut}")).unwrap(),
            [7].into_iter().collect()
        );
        for (text, line) in [(format!("{l}\n{cut}\n"), 2), (format!("{cut}\n{l}\n"), 1)] {
            match run(text) {
                Err(NodeError::Record {
                    file: "diffs",
                    line: n,
                    ..
                }) => assert_eq!(n, line),
                other => panic!("line {line}: {other:?}"),
            }
        }
    }
}
