//! What other makers pay for post-only (ALO) priority (ROADMAP M33).
//!
//! Hyperliquid sorts the tail of each price level made of orders placed in
//! the last 400 ms ([`crate::sim::ALO_PRIORITY_WINDOW_NS`]) by priority
//! rate, highest first. An order action pays for that with a grouping of
//! the form `{"p": N}`: the rate is `N / 10^8` of the order's resting
//! notional, so `p = 10_000` is 1 bp, and "ALO priority fees are deducted
//! at time of placing the order regardless of whether the order fills"
//! ([priority fees](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/priority-fees)).
//! The docs give the USDC value as `order_price * order_sz * rate`.
//!
//! The node's raw book diffs show where a priority add went
//! (`insertBefore`) but not what it paid. The node's `replica_cmds` files
//! hold every action in order with its response, so the rate of each
//! post-only order can be joined to its oid there. [`read_replica`] does
//! that for chosen assets; [`AloRates`] is what it returns, and what
//! [`crate::sim::Simulator::with_alo_priority`] reads to place a
//! hypothetical order that pays a rate of its own; [`distribution`]
//! reports the rates by distance from the best price and by hour.
//!
//! Limits. An order's oid comes from its `resting` status, so only orders
//! that rested are read; a post-only order rejected for crossing names no
//! oid ([`AloRates::not_rested`]), and whether it is charged is not in the
//! data. Modifies carry no grouping, so the orders they place pay nothing
//! (the docs support priority grouping on order actions only): those of a
//! `batchModify` are read with rate 0 ([`AloOrder::modify`]); a single
//! `modify` names no oid in its response and is only counted
//! ([`AloRates::modifies_unread`]). Rates are read for order actions where
//! every order is post-only, as the docs require for ALO priority; a
//! grouping on any other order action is counted apart
//! ([`AloRates::non_alo_priced`]).

// Rates, sizes and counts become f64 only for the report's figures.
#![allow(clippy::cast_precision_loss)]

use std::collections::VecDeque;
use std::fmt::{self, Write as _};
use std::io::BufRead;

use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::value::RawValue;

use crate::book::Book;
use crate::event::{Class, Event, EventKind, Side};
use crate::num::Px;
use crate::replay::{Observer, Replay, ReplayError};
use crate::sim::{ALO_PRIORITY_WINDOW_NS, alo_window_open, outbid_tail};

/// Priority rate units: the `p` of a grouping is this many per 1.
pub const RATE_DENOM: u64 = 100_000_000;

/// One post-only order that came to rest, read from `replica_cmds`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AloOrder {
    /// Block time, ns since the Unix epoch (UTC).
    pub ts_ns: u64,
    /// Asset id (`a` in the action).
    pub asset: u32,
    /// Side.
    pub side: Side,
    /// Limit price, as sent.
    pub px: f64,
    /// Size, as sent.
    pub sz: f64,
    /// Priority rate in units of 10^-8 (`p` of the grouping), 0 if unpaid.
    pub rate: u64,
    /// Placed by a batch modify, which carries no grouping and so pays
    /// nothing.
    pub modify: bool,
}

impl AloOrder {
    /// Rate in basis points.
    pub fn rate_bps(&self) -> f64 {
        self.rate as f64 / 1e4
    }

    /// Fee in USDC, as the docs define it: price times size times rate.
    pub fn fee_usdc(&self) -> f64 {
        self.px * self.sz * self.rate as f64 / RATE_DENOM as f64
    }
}

/// Post-only orders and their priority rates, by oid.
#[derive(Clone, Debug, Default)]
pub struct AloRates {
    /// Every post-only order on the chosen assets that rested, by oid,
    /// paid or not.
    pub orders: FxHashMap<u64, AloOrder>,
    /// Block lines read.
    pub blocks: u64,
    /// Earliest block time read, ns.
    pub first_ts_ns: Option<u64>,
    /// Latest block time read, ns.
    pub last_ts_ns: Option<u64>,
    /// Post-only orders on the chosen assets that did not rest (rejected,
    /// or an error status), skipped.
    pub not_rested: u64,
    /// Post-only orders placed by a single `modify` action. Its response
    /// names no oid, so they are not joined; they pay nothing.
    pub modifies_unread: u64,
    /// Actions on the chosen assets with a priority grouping that are not
    /// all post-only (IOC priority, whose fee is in node fills'
    /// `priorityGas`, or anything the docs do not describe).
    pub non_alo_priced: u64,
    /// The rate paid by each IOC order on the chosen assets that filled at
    /// least in part, by oid, for [`crate::node::ranked_takers`]. Orders
    /// that paid nothing are left out.
    pub ioc: FxHashMap<u64, u64>,
}

impl AloRates {
    // The simulator indexes these rates by order ID alone. Overlapping
    // files may repeat an observation but must not change its meaning.
    fn record_alo(&mut self, oid: u64, order: AloOrder) -> Result<(), String> {
        if self.ioc.contains_key(&oid)
            || self
                .orders
                .insert(oid, order)
                .is_some_and(|old| old != order)
        {
            return Err(format!("conflicting priority records for oid {oid}"));
        }
        Ok(())
    }

    fn record_ioc(&mut self, oid: u64, rate: u64) -> Result<(), String> {
        if self.orders.contains_key(&oid)
            || self.ioc.insert(oid, rate).is_some_and(|old| old != rate)
        {
            return Err(format!("conflicting priority records for oid {oid}"));
        }
        Ok(())
    }

    /// The rate an order paid, in 10^-8, or `None` if `oid` is not a
    /// post-only order read here.
    pub fn rate(&self, oid: u64) -> Option<u64> {
        self.orders.get(&oid).map(|o| o.rate)
    }

    /// Whether `ts_ns` lies inside the block times read.
    pub fn covers(&self, ts_ns: u64) -> bool {
        matches!((self.first_ts_ns, self.last_ts_ns), (Some(a), Some(b)) if a <= ts_ns && ts_ns <= b)
    }

    /// Rates only, by oid, for [`crate::sim::Simulator::with_alo_priority`].
    pub fn rate_map(&self) -> FxHashMap<u64, u64> {
        self.orders.iter().map(|(&o, a)| (o, a.rate)).collect()
    }
}

/// Whether a file is `replica_cmds` (its path names it), so that a
/// directory scan for checkpoints, which takes any file with a block
/// height in its name, leaves it out.
pub fn is_replica_cmds(path: &std::path::Path) -> bool {
    path.to_string_lossy().contains("replica_cmds")
}

/// Error reading `replica_cmds`.
#[derive(Debug)]
pub enum PriorityError {
    /// I/O failure.
    Io(std::io::Error),
    /// A malformed line.
    Line {
        /// One-based line number.
        line: usize,
        /// What was wrong.
        msg: String,
    },
}

impl fmt::Display for PriorityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "replica_cmds: {e}"),
            Self::Line { line, msg } => write!(f, "replica_cmds line {line}: {msg}"),
        }
    }
}

impl std::error::Error for PriorityError {}

impl From<std::io::Error> for PriorityError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Deserialize)]
struct Line<'a> {
    #[serde(borrow)]
    abci_block: Abci<'a>,
    resps: Resps<'a>,
}

#[derive(Deserialize)]
struct Abci<'a> {
    time: &'a str,
    #[serde(borrow)]
    signed_action_bundles: Vec<(&'a str, Bundle<'a>)>,
}

#[derive(Deserialize)]
struct Bundle<'a> {
    #[serde(borrow)]
    signed_actions: Vec<Signed<'a>>,
}

#[derive(Deserialize)]
struct Signed<'a> {
    #[serde(borrow)]
    action: &'a RawValue,
}

/// The action's type alone: every action has one, and only orders are
/// parsed further, so an action of a shape this file does not know never
/// stops the read.
#[derive(Deserialize)]
struct ActionType<'a> {
    #[serde(rename = "type")]
    ty: &'a str,
}

#[derive(Deserialize)]
struct Action {
    #[serde(default)]
    orders: Vec<OrderReq>,
    #[serde(default)]
    grouping: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct BatchModify {
    #[serde(default)]
    modifies: Vec<ModifyReq>,
}

#[derive(Deserialize)]
struct ModifyReq {
    order: OrderReq,
}

#[derive(Deserialize)]
struct Modify {
    order: OrderReq,
}

#[derive(Deserialize)]
struct OrderReq {
    a: u32,
    b: bool,
    p: String,
    s: String,
    #[serde(default)]
    t: Option<serde_json::Value>,
}

impl OrderReq {
    fn tif(&self) -> Option<&str> {
        self.t.as_ref()?.get("limit")?.get("tif")?.as_str()
    }

    fn is_alo(&self) -> bool {
        self.tif() == Some("Alo")
    }
}

#[derive(Deserialize)]
struct Resps<'a> {
    #[serde(rename = "Full", borrow)]
    full: Vec<(&'a str, Vec<&'a RawValue>)>,
}

/// An absent priority rate is unpaid. A malformed explicit rate is unknown.
fn grouping_rate(g: Option<&serde_json::Value>) -> Result<u64, String> {
    let Some(p) = g.and_then(|g| g.get("p")) else {
        return Ok(0);
    };
    p.as_u64().ok_or_else(|| "invalid priority rate".into())
}

/// Oids of the order statuses in an action response, one per order, `None`
/// where the order's status is not `kind` (`resting` or `filled`).
fn status_oids(
    resp: &RawValue,
    orders: &[OrderReq],
    assets: &[u32],
    kind: &str,
) -> Result<Vec<Option<u64>>, String> {
    let n = orders.len();
    let v: serde_json::Value = serde_json::from_str(resp.get()).map_err(|e| e.to_string())?;
    let statuses = v
        .pointer("/res/response/data/statuses")
        .and_then(serde_json::Value::as_array);
    let mut out = vec![None; n];
    if let Some(sts) = statuses {
        // An action-wide rejection may have one error for the entire batch.
        // Successful statuses need a one-to-one positional match before
        // filtering the requested assets.
        if sts.len() != n && sts.iter().any(|st| st.get(kind).is_some()) {
            return Err(format!("{} statuses for {n} orders", sts.len()));
        }
        for ((slot, st), order) in out.iter_mut().zip(sts).zip(orders) {
            if !assets.contains(&order.a) || (kind == "resting" && !order.is_alo()) {
                continue;
            }
            if let Some(success) = st.get(kind) {
                let oid = success
                    .get("oid")
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| format!("{kind} status without a valid oid"))?;
                *slot = Some(oid);
            }
        }
    }
    Ok(out)
}

/// Block time `2026-12-16T19:00:00.123456789` (UTC) to ns, read as every
/// other time in a node's files is ([`crate::node::parse_time_ns`]).
///
/// # Errors
///
/// A message if the text is not of that form or is no time a clock can
/// show: month 13, 30 February, hour 24, a leap second, a year before 1970
/// or one past what 64 bits of nanoseconds hold.
pub fn parse_time(text: &str) -> Result<u64, String> {
    crate::node::parse_time_ns(text).map_err(|_| format!("bad block time {text:?}"))
}

/// Read the post-only orders on `assets` and their priority rates from
/// `replica_cmds` lines (a node's own files, or Hyperliquid's archive of
/// them after `lz4 -d`). Lines may be read from several files in turn by
/// calling this with [`crate::node::open_many`].
///
/// # Errors
///
/// An I/O error, or a line that is not a `replica_cmds` block.
pub fn read_replica(r: impl BufRead, assets: &[u32]) -> Result<AloRates, PriorityError> {
    let mut out = AloRates::default();
    for (i, line) in r.lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        read_block(&line, assets, &mut out)
            .map_err(|msg| PriorityError::Line { line: i + 1, msg })?;
    }
    Ok(out)
}

/// Add one block's `replica_cmds` line to `out` ([`read_replica`]).
pub(crate) fn read_block(line: &str, assets: &[u32], out: &mut AloRates) -> Result<(), String> {
    let l: Line<'_> = serde_json::from_str(line).map_err(|e| e.to_string())?;
    let ts = parse_time(l.abci_block.time)?;
    out.blocks += 1;
    // A later file may repeat part of a previous file after a restart.
    out.first_ts_ns = Some(out.first_ts_ns.map_or(ts, |t| t.min(ts)));
    out.last_ts_ns = Some(out.last_ts_ns.map_or(ts, |t| t.max(ts)));
    if l.abci_block.signed_action_bundles.len() != l.resps.full.len() {
        return Err("bundles and responses differ in number".into());
    }
    for ((request_id, b), (response_id, rs)) in
        l.abci_block.signed_action_bundles.iter().zip(&l.resps.full)
    {
        if request_id != response_id {
            return Err("action and response bundle IDs differ".into());
        }
        if b.signed_actions.len() != rs.len() {
            return Err("actions and responses differ in number".into());
        }
        for (sa, resp) in b.signed_actions.iter().zip(rs) {
            let ty: ActionType<'_> =
                serde_json::from_str(sa.action.get()).map_err(|e| e.to_string())?;
            let (orders, rate, modify): (Vec<OrderReq>, u64, bool) = match ty.ty {
                "order" => {
                    let a: Action =
                        serde_json::from_str(sa.action.get()).map_err(|e| e.to_string())?;
                    if !a.orders.iter().any(|o| assets.contains(&o.a)) {
                        continue;
                    }
                    (a.orders, grouping_rate(a.grouping.as_ref())?, false)
                }
                // A batch modify carries no grouping, so pays no rate
                // (the docs support priority on order actions only).
                "batchModify" => {
                    let a: BatchModify =
                        serde_json::from_str(sa.action.get()).map_err(|e| e.to_string())?;
                    (a.modifies.into_iter().map(|m| m.order).collect(), 0, true)
                }
                "modify" => {
                    let a: Modify =
                        serde_json::from_str(sa.action.get()).map_err(|e| e.to_string())?;
                    if assets.contains(&a.order.a) && a.order.is_alo() {
                        out.modifies_unread += 1;
                    }
                    continue;
                }
                _ => continue,
            };
            if modify && !orders.iter().any(|o| assets.contains(&o.a)) {
                continue;
            }
            if !modify && !orders.iter().all(OrderReq::is_alo) {
                if rate > 0 {
                    out.non_alo_priced += 1;
                    // An IOC order's status is `filled` or an error.
                    if orders.iter().all(|o| o.tif() == Some("Ioc")) {
                        let oids = status_oids(resp, &orders, assets, "filled")?;
                        for (order, oid) in orders.iter().zip(oids) {
                            if let Some(oid) = oid.filter(|_| assets.contains(&order.a)) {
                                out.record_ioc(oid, rate)?;
                            }
                        }
                    }
                }
                continue;
            }
            let oids = status_oids(resp, &orders, assets, "resting")?;
            for (o, oid) in orders.iter().zip(oids) {
                if !assets.contains(&o.a) || !o.is_alo() {
                    continue;
                }
                let Some(oid) = oid else {
                    out.not_rested += 1;
                    continue;
                };
                let order = AloOrder {
                    ts_ns: ts,
                    asset: o.a,
                    side: if o.b { Side::Bid } else { Side::Ask },
                    px: o.p.parse().map_err(|_| format!("oid {oid}: bad price"))?,
                    sz: o.s.parse().map_err(|_| format!("oid {oid}: bad size"))?,
                    rate,
                    modify,
                };
                let notional = order.px * order.sz;
                if order.px <= 0.0
                    || order.sz <= 0.0
                    || notional <= 0.0
                    || !notional.is_finite()
                    || !order.fee_usdc().is_finite()
                {
                    return Err(format!("oid {oid}: invalid resting notional or fee"));
                }
                out.record_alo(oid, order)?;
            }
        }
    }
    Ok(())
}

/// Where a post-only add landed, counted in price levels from its side's
/// best price before it was applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Distance {
    /// A new best price (or the side was empty).
    NewBest,
    /// Joined the best level.
    Best,
    /// 1 level behind the best.
    L1,
    /// 2 to 4 levels behind.
    L2to4,
    /// 5 to 9 levels behind.
    L5to9,
    /// 10 or more levels behind.
    L10Plus,
}

impl Distance {
    /// All buckets, nearest first.
    pub const ALL: [Self; 6] = [
        Self::NewBest,
        Self::Best,
        Self::L1,
        Self::L2to4,
        Self::L5to9,
        Self::L10Plus,
    ];

    /// Short label.
    pub fn label(self) -> &'static str {
        match self {
            Self::NewBest => "new best",
            Self::Best => "at best",
            Self::L1 => "1 behind",
            Self::L2to4 => "2-4 behind",
            Self::L5to9 => "5-9 behind",
            Self::L10Plus => "10+ behind",
        }
    }

    fn of(book: &Book, side: Side, px: Px) -> Self {
        let better = |p: Px| match side {
            Side::Bid => p > px,
            Side::Ask => p < px,
        };
        let mut n = 0usize;
        let mut best = None;
        for (p, level) in book.levels_best_first(side) {
            // A fill to zero can precede the removal of its last order.
            if level.total == 0 {
                continue;
            }
            best.get_or_insert(p);
            if n >= 10 || !better(p) {
                break;
            }
            n += 1;
        }
        match n {
            0 if best == Some(px) => Self::Best,
            0 => Self::NewBest,
            1 => Self::L1,
            2..=4 => Self::L2to4,
            5..=9 => Self::L5to9,
            _ => Self::L10Plus,
        }
    }
}

/// Rates of one group of post-only adds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bucket {
    /// Post-only adds joined to `replica_cmds`.
    pub adds: u64,
    /// Of those, adds that paid a rate.
    pub paid: u64,
    /// Rates paid, in bps, sorted (paid adds only).
    pub paid_bps: Vec<f64>,
    /// Fees paid, USDC, total.
    pub fees_usdc: f64,
    /// Resting notional of the paid adds, USDC.
    pub paid_notional_usdc: f64,
}

impl Bucket {
    fn push(&mut self, o: &AloOrder) {
        self.adds += 1;
        if o.rate > 0 {
            self.paid += 1;
            self.paid_bps.push(o.rate_bps());
            self.fees_usdc += o.fee_usdc();
            self.paid_notional_usdc += o.px * o.sz;
        }
    }

    fn finish(&mut self) {
        self.paid_bps.sort_by(f64::total_cmp);
    }

    /// Share of adds that paid.
    pub fn paid_share(&self) -> f64 {
        if self.adds == 0 {
            0.0
        } else {
            self.paid as f64 / self.adds as f64
        }
    }

    /// The `q` quantile (0 to 1, nearest rank) of the rates paid, in bps.
    pub fn quantile_bps(&self, q: f64) -> Option<f64> {
        let n = self.paid_bps.len();
        if n == 0 {
            return None;
        }
        // Nearest rank: the smallest k with k / n >= q.
        let k = crate::delays::nearest_rank(q, n);
        Some(self.paid_bps[k - 1])
    }
}

/// Distribution of post-only priority rates on one coin's replay.
#[derive(Clone, Debug, Default)]
pub struct Distribution {
    /// Blocks replayed.
    pub blocks: u64,
    /// Every joined add.
    pub all: Bucket,
    /// By distance from the best price.
    pub by_distance: Vec<(Distance, Bucket)>,
    /// By UTC hour, as ns of the hour's start.
    pub by_hour: Vec<(u64, Bucket)>,
    /// Post-only adds in the replay (class maker) with no order read from
    /// `replica_cmds` (outside its blocks, or a modify's new order).
    pub adds_unjoined: u64,
    /// Adds with `insertBefore` (placed ahead of a resting order) whose
    /// order was read from `replica_cmds`.
    pub insert_before_adds: u64,
    /// Adds with `insertBefore` in the blocks `replica_cmds` covers whose
    /// order was not read there, so whose rate is unknown. They are not in
    /// [`Self::insert_before_adds`] or the checks on it.
    pub insert_before_unjoined: u64,
    /// Of those, adds whose order paid no rate: a placement the rate
    /// cannot explain. Zero on consistent data.
    pub insert_before_unpaid: u64,
    /// Adds with `insertBefore` whose anchor (the order they went in front
    /// of) is a post-only order read from `replica_cmds`.
    pub insert_before_anchor_known: u64,
    /// Of those, adds whose anchor paid at least as much: the docs' sort
    /// (highest rate first) cannot explain them. Zero on consistent data.
    pub insert_before_not_outbid: u64,
}

struct Collect<'r> {
    rates: &'r AloRates,
    d: Distribution,
    dist: FxHashMap<Distance, Bucket>,
    hour: FxHashMap<u64, Bucket>,
}

impl Observer for Collect<'_> {
    fn on_event(&mut self, book: &Book, e: &Event) {
        let EventKind::Add { insert_before, .. } = e.kind else {
            return;
        };
        if let Some(o) = self.rates.orders.get(&e.oid) {
            let k = Distance::of(book, e.side, e.px);
            self.d.all.push(o);
            self.dist.entry(k).or_default().push(o);
            self.hour
                .entry(e.ts_ns - e.ts_ns % 3_600_000_000_000)
                .or_default()
                .push(o);
            if let Some(anchor) = insert_before {
                self.d.insert_before_adds += 1;
                if o.rate == 0 {
                    self.d.insert_before_unpaid += 1;
                }
                if let Some(a) = self.rates.rate(anchor) {
                    self.d.insert_before_anchor_known += 1;
                    if a >= o.rate {
                        self.d.insert_before_not_outbid += 1;
                    }
                }
            }
        } else if self.rates.covers(e.ts_ns) {
            if e.class == Class::Maker {
                self.d.adds_unjoined += 1;
            }
            if insert_before.is_some() {
                self.d.insert_before_unjoined += 1;
            }
        }
    }
}

/// Run `replay` to its end and report the rates of the post-only adds
/// found in `rates`, by distance from the best price on their side (before
/// the add) and by hour. Give it a verified replay
/// ([`crate::source::Loaded::verify`]): nothing is reported on data no
/// checkpoint checked.
///
/// # Errors
///
/// A [`ReplayError`] if an event does not apply.
pub fn distribution(mut replay: Replay<'_>, rates: &AloRates) -> Result<Distribution, ReplayError> {
    replay.check_failure()?;
    let mut c = Collect {
        rates,
        d: Distribution::default(),
        dist: FxHashMap::default(),
        hour: FxHashMap::default(),
    };
    while let Some(b) = replay.step_observed(&mut c) {
        b?;
    }
    let Collect {
        mut d,
        mut dist,
        hour,
        ..
    } = c;
    d.all.finish();
    d.by_distance = Distance::ALL
        .iter()
        .filter_map(|k| {
            dist.remove(k).map(|mut b| {
                b.finish();
                (*k, b)
            })
        })
        .collect();
    let mut hours: Vec<_> = hour.into_iter().collect();
    hours.sort_by_key(|(h, _)| *h);
    for (_, b) in &mut hours {
        b.finish();
    }
    d.by_hour = hours;
    d.blocks = replay.blocks_done();
    Ok(d)
}

/// How the simulator's placement rule for a paying order compares with where
/// the node put each real one ([`check_placements`]). "Places" are resting
/// orders gone ahead of, counted from the back of the level.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Placements {
    /// Post-only adds that paid a rate, from 400 ms into the data on:
    /// before that, the age of the orders already resting is not known.
    pub paid: u64,
    /// Of those, adds the node put in front of at least one resting order.
    pub jumped: u64,
    /// Of `jumped`, adds the rule puts in exactly the same place.
    pub jumped_exact: u64,
    /// Of `paid`, adds the rule puts in exactly the same place, those that
    /// went to the back included.
    pub exact: u64,
    /// [`Self::exact`] if ages were taken between the block times as they
    /// are, not cut to whole milliseconds as the node (and the simulator)
    /// does. Some orders of 399 to 400 ms then count as young.
    pub exact_uncut: u64,
    /// Of `paid`, adds the rule puts further ahead than the node did.
    pub too_far_ahead: u64,
    /// Of `paid`, adds the rule puts further back than the node did.
    pub too_far_back: u64,
    /// Of `paid`, adds to a level whose last order was too old to go ahead
    /// of but paid less: the 400 ms limit alone kept the add behind it.
    pub stopped_by_age: u64,
    /// Post-only adds read as unpaid that the node still put in front of a
    /// resting order. Zero on consistent data.
    pub unpaid_jumped: u64,
}

struct Placed<'r> {
    rates: &'r AloRates,
    by_oid: FxHashMap<u64, u64>,
    /// Block times of the adds of the last 400 ms, oldest first, and by oid.
    young: VecDeque<(u64, u64)>,
    added: FxHashMap<u64, u64>,
    first_ts_ns: Option<u64>,
    out: Placements,
}

impl Observer for Placed<'_> {
    fn on_event(&mut self, book: &Book, e: &Event) {
        // A replay may begin with trades or cancellations of seed orders.
        let first = *self.first_ts_ns.get_or_insert(e.ts_ns);
        let EventKind::Add { insert_before, .. } = e.kind else {
            return;
        };
        while let Some(&(t, o)) = self.young.front() {
            // Kept to the end of the uncut window, which is never earlier.
            if e.ts_ns.saturating_sub(t) < ALO_PRIORITY_WINDOW_NS {
                break;
            }
            // The id can have returned since this queue entry was made.
            if self.added.get(&o) == Some(&t) {
                self.added.remove(&o);
            }
            self.young.pop_front();
        }
        let ages_known = e.ts_ns.saturating_sub(first) >= ALO_PRIORITY_WINDOW_NS;
        if let Some(o) = self.rates.orders.get(&e.oid).filter(|_| ages_known) {
            if o.rate == 0 {
                self.out.unpaid_jumped += u64::from(insert_before.is_some());
            } else {
                // Each comparison only needs the tail up to its first blocker.
                let from_back = || book.iter_level_orders_rev(e.side, e.px).map(|(oid, _)| oid);
                let place = |young: &dyn Fn(u64) -> bool| {
                    outbid_tail(from_back(), o.rate, young, &self.by_oid)
                };
                let is_young = |x: u64| {
                    let placed = self.added.get(&x);
                    placed.is_some_and(|&t| alo_window_open(t, e.ts_ns))
                };
                let rule = place(&is_young);
                let uncut = place(&|x| self.added.contains_key(&x));
                let node = insert_before
                    .and_then(|a| from_back().position(|x| x == a))
                    .map_or(0, |i| i + 1);
                let too_old = from_back().next().is_some_and(|x| {
                    !is_young(x) && self.by_oid.get(&x).copied().unwrap_or(0) < o.rate
                });
                let n = &mut self.out;
                n.paid += 1;
                n.jumped += u64::from(node > 0);
                n.jumped_exact += u64::from(node > 0 && rule == node);
                n.exact += u64::from(rule == node);
                n.too_far_ahead += u64::from(rule > node);
                n.too_far_back += u64::from(rule < node);
                n.exact_uncut += u64::from(uncut == node);
                n.stopped_by_age += u64::from(too_old);
            }
        }
        self.young.push_back((e.ts_ns, e.oid));
        self.added.insert(e.oid, e.ts_ns);
    }
}

/// Put every real post-only order that paid a rate through the rule
/// [`crate::sim::Simulator::with_alo_priority`] uses to place a paying
/// order, at the moment it arrived, and compare with where the node put it
/// (`insertBefore`). No fills are involved: this checks the placement rule
/// alone, with the arrival order inside the block taken from the data.
///
/// # Errors
///
/// A [`ReplayError`] if an event does not apply.
pub fn check_placements(
    mut replay: Replay<'_>,
    rates: &AloRates,
) -> Result<Placements, ReplayError> {
    replay.check_failure()?;
    let mut c = Placed {
        rates,
        by_oid: rates.rate_map(),
        young: VecDeque::new(),
        added: FxHashMap::default(),
        first_ts_ns: None,
        out: Placements::default(),
    };
    while let Some(b) = replay.step_observed(&mut c) {
        b?;
    }
    Ok(c.out)
}

impl Bucket {
    /// Summary as JSON: counts, the share that paid, rate quantiles in bps
    /// (paid adds only) and fees in USDC.
    pub fn summary(&self) -> serde_json::Value {
        serde_json::json!({
            "adds": self.adds,
            "paid": self.paid,
            "paid_share": self.paid_share(),
            "rate_bps_p50": self.quantile_bps(0.5),
            "rate_bps_p90": self.quantile_bps(0.9),
            "rate_bps_p99": self.quantile_bps(0.99),
            "rate_bps_max": self.quantile_bps(1.0),
            "fees_usdc": self.fees_usdc,
            "paid_notional_usdc": self.paid_notional_usdc,
        })
    }

    fn row(&self, label: &str) -> String {
        let q = |x: Option<f64>| x.map_or_else(|| "-".to_owned(), |v| format!("{v:.4}"));
        format!(
            "{label:<20} {:>9} {:>8} {:>6.1}% {:>7} {:>7} {:>7} {:>7} {:>12.2}\n",
            self.adds,
            self.paid,
            100.0 * self.paid_share(),
            q(self.quantile_bps(0.5)),
            q(self.quantile_bps(0.9)),
            q(self.quantile_bps(0.99)),
            q(self.quantile_bps(1.0)),
            self.fees_usdc,
        )
    }
}

/// `2026-12-16 19:00` for the hour starting at `ns` (UTC).
fn hour_label(ns: u64) -> String {
    let secs = ns / 1_000_000_000;
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{day:02} {:02}:00", (secs / 3600) % 24)
}

impl Distribution {
    /// The report as JSON.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "blocks": self.blocks,
            "all": self.all.summary(),
            "by_distance": self.by_distance.iter().map(|(k, b)| {
                let mut v = b.summary();
                v["distance"] = k.label().into();
                v
            }).collect::<Vec<_>>(),
            "by_hour": self.by_hour.iter().map(|(h, b)| {
                let mut v = b.summary();
                v["hour_start_ns"] = (*h).into();
                v
            }).collect::<Vec<_>>(),
            "adds_unjoined": self.adds_unjoined,
            "insert_before_adds": self.insert_before_adds,
            "insert_before_unjoined": self.insert_before_unjoined,
            "insert_before_unpaid": self.insert_before_unpaid,
            "insert_before_anchor_known": self.insert_before_anchor_known,
            "insert_before_not_outbid": self.insert_before_not_outbid,
        })
    }

    /// The report as a table.
    pub fn to_text(&self) -> String {
        let mut out = format!(
            "{:<20} {:>9} {:>8} {:>7} {:>7} {:>7} {:>7} {:>7} {:>12}\n",
            "post-only adds",
            "adds",
            "paid",
            "paid",
            "p50 bp",
            "p90 bp",
            "p99 bp",
            "max bp",
            "fees USDC"
        );
        for (k, b) in &self.by_distance {
            out += &b.row(k.label());
        }
        out += &self.all.row("all");
        if self.by_hour.len() > 1 {
            out += "\nby hour (UTC)\n";
            for (h, b) in &self.by_hour {
                out += &b.row(&hour_label(*h));
            }
        }
        let _ = write!(
            out,
            "\n{} blocks with an event of this coin. Rates are fractions of resting notional (1 bp = p 10,000); fees = px * sz * rate, charged at placement whether or not the order fills.\n\
             Adds placed ahead of a resting order (insertBefore) read from replica_cmds: {}; unpaid: {} (should be 0); anchor's rate known: {}, of which anchor paid as much or more: {} (should be 0); not read (rate unknown): {}.\n\
             Post-only adds in covered blocks with no order read (single modifies, which name no oid, and actions mixing post-only with other orders): {}.\n",
            self.blocks,
            self.insert_before_adds,
            self.insert_before_unpaid,
            self.insert_before_anchor_known,
            self.insert_before_not_outbid,
            self.insert_before_unjoined,
            self.adds_unjoined
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One block: a paid post-only order on asset 5, an unpaid one, a
    /// post-only order that did not rest, a priced IOC, an order on
    /// another asset, a cancel, and an action of a shape not known here.
    const LINE: &str = r#"{"abci_block":{"time":"2026-12-16T19:00:00.5","signed_action_bundles":[["h0",{"signed_actions":[
        {"action":{"type":"order","orders":[{"a":5,"b":true,"p":"100.5","s":"2","r":false,"t":{"limit":{"tif":"Alo"}}}],"grouping":{"p":20000}}},
        {"action":{"type":"order","orders":[{"a":5,"b":false,"p":"101","s":"1","r":false,"t":{"limit":{"tif":"Alo"}}},{"a":5,"b":false,"p":"99","s":"1","r":false,"t":{"limit":{"tif":"Alo"}}}],"grouping":"na"}},
        {"action":{"type":"order","orders":[{"a":5,"b":true,"p":"102","s":"1","r":false,"t":{"limit":{"tif":"Ioc"}}}],"grouping":{"p":80000}}},
        {"action":{"type":"order","orders":[{"a":0,"b":true,"p":"1","s":"1","r":false,"t":{"limit":{"tif":"Alo"}}}],"grouping":{"p":1}}},
        {"action":{"type":"cancel","cancels":[{"a":5,"o":1}]}},
        {"action":{"type":"someNewAction","orders":"not a list"}},
        {"action":{"type":"batchModify","modifies":[{"oid":7,"order":{"a":5,"b":false,"p":"103","s":"1","r":false,"t":{"limit":{"tif":"Alo"}}}},{"oid":8,"order":{"a":5,"b":false,"p":"104","s":"1","r":false,"t":{"limit":{"tif":"Gtc"}}}}]}},
        {"action":{"type":"modify","oid":9,"order":{"a":5,"b":true,"p":"98","s":"1","r":false,"t":{"limit":{"tif":"Alo"}}}}}
    ]}]]},"resps":{"Full":[["h0",[
        {"res":{"status":"ok","response":{"type":"order","data":{"statuses":[{"resting":{"oid":11}}]}}}},
        {"res":{"status":"ok","response":{"type":"order","data":{"statuses":[{"resting":{"oid":12}},{"error":"Post only order would have immediately matched"}]}}}},
        {"res":{"status":"ok","response":{"type":"order","data":{"statuses":[{"filled":{"totalSz":"1","avgPx":"102","oid":13}}]}}}},
        {"res":{"status":"ok","response":{"type":"order","data":{"statuses":[{"resting":{"oid":14}}]}}}},
        {"res":{"status":"ok","response":{"type":"cancel","data":{"statuses":["success"]}}}},
        {"res":{"status":"err","response":"unknown"}},
        {"res":{"status":"ok","response":{"type":"order","data":{"statuses":[{"resting":{"oid":15}},{"resting":{"oid":16}}]}}}},
        {"res":{"status":"ok","response":{"type":"default"}}}
    ]]]}}"#;

    fn one_line() -> String {
        LINE.lines().map(str::trim).collect()
    }

    #[test]
    fn mismatched_response_bundle_cannot_supply_order_ids() {
        let bad = one_line().replace(r#""Full":[["h0""#, r#""Full":[["h1""#);
        assert!(read_replica(bad.as_bytes(), &[5]).is_err());
    }

    #[test]
    fn resting_terms_cannot_poison_priority_notional() {
        for (wire, bad) in [
            (r#""p":"100.5""#, r#""p":"bad""#),
            (r#""s":"2""#, r#""s":"-2""#),
            (r#""p":"100.5""#, r#""p":"1e308""#),
            (r#""s":"2""#, r#""s":"NaN""#),
        ] {
            let line = one_line().replacen(wire, bad, 1);
            assert!(read_replica(line.as_bytes(), &[5]).is_err(), "{bad}");
        }
    }

    #[test]
    fn replica_rates_are_read_by_oid() {
        let r = read_replica(one_line().as_bytes(), &[5]).unwrap();
        assert_eq!(r.blocks, 1);
        assert_eq!(
            r.orders.len(),
            3,
            "two rested post-only orders, one batch modify"
        );
        assert_eq!((r.rate(15), r.orders[&15].modify), (Some(0), true));
        assert_eq!(r.rate(16), None, "a GTC placed by a batch modify");
        assert_eq!(r.ioc.iter().collect::<Vec<_>>(), [(&13, &80_000)]);
        assert_eq!(r.modifies_unread, 1);
        let paid = r.orders[&11];
        assert_eq!(
            (paid.rate, paid.side, paid.px, paid.sz),
            (20_000, Side::Bid, 100.5, 2.0)
        );
        assert!((paid.rate_bps() - 2.0).abs() < 1e-12);
        assert!((paid.fee_usdc() - 100.5 * 2.0 * 2e-4).abs() < 1e-12);
        assert_eq!(r.rate(12), Some(0));
        assert_eq!(r.rate(14), None, "other asset");
        assert_eq!(r.not_rested, 1);
        assert_eq!(r.non_alo_priced, 1, "the IOC");
        let t = parse_time("2026-12-16T19:00:00.5").unwrap();
        assert!(r.covers(t) && !r.covers(t + 1));
        let bad = one_line().replace(r#"["h0",[{"res""#, r#"["h0",[{"x":0},{"res""#);
        assert!(
            read_replica(bad.as_bytes(), &[5]).is_err(),
            "responses out of line"
        );
    }

    #[test]
    fn paid_rate_quantile_respects_the_exact_share() {
        let mut bucket = Bucket::default();
        bucket.paid_bps.extend([1.0; 55]);
        bucket.paid_bps.extend([9.0; 45]);
        assert_eq!(bucket.quantile_bps(0.55), Some(1.0));
        assert_eq!(bucket.quantile_bps(0.550_001), Some(9.0));
    }

    #[test]
    fn rates_are_bucketed_by_distance_from_the_best() {
        use crate::event::Class;
        use crate::num::Sz;
        use crate::replay::ReplayConfig;
        let ts = parse_time("2026-12-16T19:00:00.5").unwrap();
        let add = |seq, oid, px, ib| Event {
            ts_ns: ts,
            block: None,
            seq,
            oid,
            side: Side::Bid,
            px: Px(px),
            kind: EventKind::Add {
                sz: Sz(1),
                insert_before: ib,
            },
            class: Class::Maker,
        };
        // 1 and 2 build the bid side at 100 and 99; 11 (paid) joins 100,
        // 12 (unpaid) goes in front of 2 at 99, one level behind; 3 has
        // no replica order.
        let ev = [
            add(0, 1, 100, None),
            add(1, 2, 99, None),
            add(2, 11, 100, None),
            add(3, 12, 99, Some(2)),
            add(4, 3, 101, None),
        ];
        let r = read_replica(one_line().as_bytes(), &[5]).unwrap();
        let replay = Replay::new(Book::default(), &ev, ReplayConfig::default());
        let d = distribution(replay, &r).unwrap();
        assert_eq!((d.all.adds, d.all.paid), (2, 1));
        assert_eq!(d.by_distance.len(), 2);
        assert_eq!(d.by_distance[0].0, Distance::Best);
        assert_eq!(d.by_distance[0].1.paid_bps, vec![2.0]);
        assert_eq!(d.by_distance[1].0, Distance::L1);
        assert_eq!(d.by_distance[1].1.paid, 0);
        assert_eq!((d.insert_before_adds, d.insert_before_unpaid), (1, 1));
        // 12 went in front of 2, which has no replica order.
        assert_eq!(d.insert_before_anchor_known, 0);
        assert_eq!(d.adds_unjoined, 3, "oids 1, 2, 3");
        assert_eq!(d.all.quantile_bps(0.5), Some(2.0));
        assert!(d.to_text().contains("at best"));
        assert_eq!(d.to_json()["all"]["paid"], 1);
    }

    #[test]
    fn hours_are_labeled_by_date() {
        let t = parse_time("2026-12-16T19:00:00").unwrap();
        assert_eq!(hour_label(t), "2026-12-16 19:00");
        assert_eq!(
            hour_label(parse_time("2024-02-29T23:59:59").unwrap()),
            "2024-02-29 23:00"
        );
        assert_eq!(hour_label(0), "1970-01-01 00:00");
    }

    #[test]
    fn block_time_parses_to_ns() {
        assert_eq!(parse_time("1970-01-01T00:00:01").unwrap(), 1_000_000_000);
        assert_eq!(
            parse_time("2026-04-13T00:00:00").unwrap(),
            crate::sim::PRIORITY_FEES_LIVE_NS
        );
        assert_eq!(
            parse_time("2026-04-13T00:00:00.5").unwrap(),
            crate::sim::PRIORITY_FEES_LIVE_NS + 500_000_000
        );
        assert_eq!(parse_time("2026-04-13T00:00:00.000000001").unwrap() % 10, 1);
        assert!(parse_time("2026-04-13 00:00:00").is_err());
        assert!(parse_time("2026-04-13T00:00:00.1234567890").is_err());
        // As in the node's other files, a `Z` may follow fractional seconds.
        assert_eq!(
            parse_time("2026-04-13T00:00:00.5Z").unwrap(),
            crate::sim::PRIORITY_FEES_LIVE_NS + 500_000_000
        );
        // A time no clock can show is refused. It was read as another moment.
        for bad in [
            "2026-13-45T99:99:99",
            "2026-02-30T00:00:00",
            "2026-04-13T24:00:00",
            "2026-04-13T00:00:60",
            "2026-4-13T00:00:00",
            "9999-01-01T00:00:00",
        ] {
            assert!(parse_time(bad).is_err(), "{bad}");
        }
    }
}
