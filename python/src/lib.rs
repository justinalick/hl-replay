//! Python bindings for hyperghost: load and reconcile Oxford L4 data or a
//! Hyperliquid node's own files, then read events and per-block book state
//! as columns for Polars, and simulate hypothetical orders.

mod columns;
mod cost_series;
mod depth;
mod live;
mod multi;
mod outside;
mod portfolio;
mod risk;
mod tools;

use std::num::NonZeroU64;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use hyperghost::check::WindowReader;
use hyperghost::delays::{Action, Delays, Sample};
use hyperghost::hftbacktest;
use hyperghost::node::{self, NodeReader, PaidTaker, ranked_takers};
use hyperghost::oxford;
use hyperghost::oxford::hours::{Carried, Edges, older_orders};
use hyperghost::reconcile::replay_oxford;
use hyperghost::replay::{Replay, ReplayConfig, next_block};
use hyperghost::sim::{
    CancelTiming, Flow, Liquidity, OrderId, RankedTaker, SimConfig, Simulator, Status, Tif,
};
use hyperghost::snapshot::{self, At, Stamp};
use hyperghost::source::{Market, NodeDir, Window};
use hyperghost::strategy::{self, Ctx, Fees, Pnl, Runner, Strategy};
use hyperghost::{Book, Event, EventKind, Px, Scale, Side, Sz};
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyList, PyTuple};

fn err(e: impl std::fmt::Display) -> PyErr {
    PyRuntimeError::new_err(e.to_string())
}

fn divisor(decimals: u32) -> f64 {
    10f64.powi(i32::try_from(decimals).unwrap_or(0))
}

/// New Python `bytes` of the lengths `lens`, in that order, whose contents
/// one call of `fill` writes: it gets every buffer at once, zeroed.
///
/// A column is written where Python will read it, with no copy in between.
/// PyO3 lends the buffer of a new object only inside a closure, so each
/// buffer is borrowed inside the one before it.
fn bytes_filled<'py>(
    py: Python<'py>,
    lens: &[usize],
    fill: &mut dyn FnMut(&mut [&mut [u8]]),
) -> PyResult<Vec<Bound<'py, PyBytes>>> {
    fn nest<'py>(
        py: Python<'py>,
        lens: &[usize],
        held: &mut [&mut [u8]],
        fill: &mut dyn FnMut(&mut [&mut [u8]]),
        made: &mut Vec<Bound<'py, PyBytes>>,
    ) -> PyResult<()> {
        let Some((&len, rest)) = lens.split_first() else {
            fill(held);
            return Ok(());
        };
        let bytes = PyBytes::new_with(py, len, |buffer| {
            let mut all: Vec<&mut [u8]> = held.iter_mut().map(|b| &mut **b).collect();
            all.push(buffer);
            nest(py, rest, &mut all, fill, made)
        })?;
        made.push(bytes);
        Ok(())
    }
    let mut made = Vec::with_capacity(lens.len());
    nest(py, lens, &mut [], fill, &mut made)?;
    made.reverse(); // the innermost was finished first
    Ok(made)
}

/// Reconciled data for one coin: events and the book they start from.
#[pyclass(frozen)]
struct Session {
    /// Windows of a recording without checkpoints that were joined
    /// (`OxfordHours`): this one runs from seam `.0` to seam `.1`.
    seams: Option<(u64, u64)>,
    /// The book after the last event, to carry over the next seam.
    end: Option<Arc<Carried>>,
    /// Exact inclusive checkpoint range. Coin events can start later or end earlier.
    node_bounds: Option<(u64, u64)>,
    #[pyo3(get)]
    statuses_given: bool,
    events: Arc<Vec<Event>>,
    /// Block times where a historical taker paid a priority fee; `None`
    /// for Oxford data (before the fees).
    paid: Option<Arc<Vec<u64>>>,
    /// The takers that paid, in the same data.
    paid_takers: Arc<Vec<PaidTaker>>,
    paid_heights: Arc<Vec<u64>>,
    seed: Book,
    cfg: ReplayConfig,
    scale: Scale,
    px_div: f64,
    sz_div: f64,
    report: Vec<(&'static str, usize)>,
}

/// The parsed files of one window of an Oxford-layout dataset.
type OxfordFiles = oxford::Parsed;

type OxfordPaths = (PathBuf, PathBuf, PathBuf);

/// Read the files of one window. Several sets of files are read as one, end
/// to end.
fn read_oxford(files: &[OxfordPaths], coin: &str, scale: Scale) -> Result<OxfordFiles, String> {
    let all = |pick: fn(&OxfordPaths) -> &PathBuf| -> Vec<&std::path::Path> {
        files.iter().map(|f| pick(f).as_path()).collect()
    };
    oxford::read_window(&all(|f| &f.0), &all(|f| &f.1), &all(|f| &f.2), coin, scale)
        .map_err(|e| e.to_string())
}

fn coin_scale(coin: &str) -> PyResult<Scale> {
    Scale::for_coin(coin).ok_or_else(|| PyValueError::new_err(format!("unknown coin {coin}")))
}

/// Load an Oxford L4 window and reconcile it. Raises on any inconsistency.
#[pyfunction]
fn load_oxford(
    diffs: PathBuf,
    statuses: PathBuf,
    trades: PathBuf,
    coin: &str,
) -> PyResult<Session> {
    let scale = coin_scale(coin)?;
    let f = read_oxford(&[(diffs, statuses, trades)], coin, scale).map_err(err)?;
    if f.diffs.is_empty() && f.trades.is_empty() {
        return Err(PyValueError::new_err(format!(
            "no {coin} rows in the book diffs or trades: the files hold another coin, or are \
             empty. Pass coin= the coin they were fetched for (it defaults to BTC)"
        )));
    }
    let joined = oxford::join(&f.diffs, &f.statuses, &f.trades, scale);
    Ok(oxford_session(joined, &f.statuses, scale).map_err(err)?.0)
}

/// Reconcile a joined window from the seed it holds. Also returns the book
/// it ends with.
fn oxford_session(
    joined: oxford::Joined,
    statuses: &[oxford::StatusRecord],
    scale: Scale,
) -> Result<(Session, Carried), String> {
    let (book, r) = replay_oxford(&joined, statuses, scale).map_err(|e| e.to_string())?;
    let seed = joined.seeded_book().map_err(|e| e.to_string())?;
    let end = Carried::new(book, &joined);
    let session = Session {
        seams: None,
        end: None,
        node_bounds: None,
        statuses_given: false,
        events: Arc::new(joined.events),
        paid: None,
        paid_takers: Arc::default(),
        paid_heights: Arc::default(),
        seed,
        cfg: ReplayConfig::default(),
        scale,
        px_div: divisor(scale.px_decimals),
        sz_div: divisor(scale.sz_decimals),
        report: vec![
            ("events", r.events),
            ("blocks", r.blocks),
            ("blocks_with_several_batches", r.blocks_with_several_batches),
            ("whole_book_checks", r.whole_book_checks),
            ("modifies", r.modifies),
            ("seeds", r.seeds),
            ("seeds_moved_ahead", r.seeds_moved_ahead),
            ("trades_off_book", r.trades_off_book),
            ("fills", r.fills),
            ("fills_time_confirmed", r.fills_time_confirmed),
            ("fills_size_confirmed", r.fills_size_confirmed),
            ("resizes", r.resizes),
            ("removes_fill", r.removes.0),
            ("removes_cancel", r.removes.1),
            ("resting_at_end", r.resting_at_end),
        ],
    };
    Ok((session, end))
}

/// Consecutive windows of an Oxford-layout dataset, loaded one at a time so
/// that a run can carry from each to the next (`hyperghost::oxford::hours`).
/// The caller vouches that the windows meet: no block between two of them is
/// missing.
#[pyclass(frozen)]
struct OxfordHours {
    /// Per window, one or more sets of files, read end to end.
    files: Vec<Vec<OxfordPaths>>,
    coin: String,
    scale: Scale,
    /// Per window, its edges, or why it cannot be read.
    edges: Vec<Result<Edges, String>>,
}

#[pymethods]
impl OxfordHours {
    /// Reads every window once, one in memory at a time, for the orders at
    /// its edges.
    #[new]
    fn new(py: Python<'_>, files: Vec<Vec<OxfordPaths>>, coin: String) -> PyResult<Self> {
        let scale = coin_scale(&coin)?;
        let mut edges = Vec::with_capacity(files.len());
        for f in &files {
            py.check_signals()?;
            edges.push(py.detach(|| {
                let f = read_oxford(f, &coin, scale)?;
                let joined = oxford::join(&f.diffs, &f.statuses, &f.trades, scale);
                Ok(Edges::new(&joined, &f.statuses))
            }));
        }
        Ok(Self {
            files,
            coin,
            scale,
            edges,
        })
    }

    /// How many windows from `i` on can be one run as far as the orders at
    /// their edges tell. Loading them can still find that fewer can.
    fn reach(&self, i: usize) -> usize {
        older_orders(&self.readable(i)).1
    }

    /// Load and reconcile window `i`. Without `before` it starts a run, with
    /// the older orders that the `count` windows from it on touch in its
    /// book. With `before`, window `i - 1` as loaded here, it starts from
    /// the book that one ended with. Raises `RuntimeError` when anything
    /// disagrees.
    #[pyo3(signature = (i, count = 1, before = None))]
    fn load(
        &self,
        py: Python<'_>,
        i: usize,
        count: usize,
        before: Option<PyRef<'_, Session>>,
    ) -> PyResult<Session> {
        let path = self
            .files
            .get(i)
            .ok_or_else(|| PyValueError::new_err("no such window"))?;
        let carried = before
            .map(|b| match (b.seams, &b.end) {
                (Some((_, seam)), Some(end)) if seam == i as u64 => Ok(Arc::clone(end)),
                _ => Err(PyValueError::new_err(
                    "`before` must be the window before this one",
                )),
            })
            .transpose()?;
        py.detach(|| {
            let f = read_oxford(path, &self.coin, self.scale)?;
            let mut windows = self.readable(i);
            windows.truncate(count);
            let later = match carried {
                None => older_orders(&windows).0,
                Some(_) => oxford::Later::default(),
            };
            let mut joined =
                oxford::join_with(&f.diffs, &f.statuses, &f.trades, self.scale, &later);
            if let Some(c) = &carried {
                joined.continue_from(c).map_err(|e| e.to_string())?;
            }
            let (mut s, end) = oxford_session(joined, &f.statuses, self.scale)?;
            // Block numbers were checked when the files were fetched, so a
            // long time between two blocks is the chain's own pause.
            s.cfg.check_heights = false;
            s.end = Some(Arc::new(end));
            s.seams = Some((i as u64, i as u64 + 1));
            Ok(s)
        })
        .map_err(|e: String| PyRuntimeError::new_err(e))
    }
}

impl OxfordHours {
    /// The edges of the windows from `i` to the first that cannot be read.
    fn readable(&self, i: usize) -> Vec<&Edges> {
        self.edges
            .get(i..)
            .unwrap_or_default()
            .iter()
            .map_while(|e| e.as_ref().ok())
            .collect()
    }
}

/// The block a checkpoint file is the book after, from its name: the last
/// run of six or more digits (`hl-node compute-l4-snapshots` names files
/// by height).
fn height_from_name(path: &std::path::Path) -> Option<u64> {
    let name = path.file_name()?.to_string_lossy();
    name.split(|c: char| !c.is_ascii_digit())
        .rfind(|t| t.len() >= 6)?
        .parse()
        .ok()
}

/// Load a node's files for one coin and reconcile them against the node's
/// checkpoints. Raises on any difference.
#[pyfunction]
#[allow(clippy::too_many_arguments)] // mirrors the Python keyword arguments
#[pyo3(signature = (diffs, fills, checkpoints, coin, sz_decimals, statuses = None, heights = None, to_block = None, *, spot = false))]
fn load_node(
    diffs: Vec<PathBuf>,
    fills: Vec<PathBuf>,
    checkpoints: Vec<PathBuf>,
    coin: &str,
    sz_decimals: u32,
    statuses: Option<Vec<PathBuf>>,
    heights: Option<Vec<u64>>,
    to_block: Option<u64>,
    spot: bool,
) -> PyResult<Session> {
    let precision = if spot { 8 } else { 6 };
    if sz_decimals > precision {
        return Err(PyValueError::new_err(
            "sz_decimals must be 0 to 6 (perps) or 0 to 8 (spot)",
        ));
    }
    if checkpoints.is_empty() {
        return Err(PyValueError::new_err(
            "at least one checkpoint is needed: the book the diffs start from",
        ));
    }
    if heights
        .as_ref()
        .is_some_and(|h| h.len() != checkpoints.len())
    {
        return Err(PyValueError::new_err("give one height per checkpoint"));
    }
    let scale = Scale {
        px_decimals: precision - sz_decimals,
        sz_decimals,
    };
    let mut cks = Vec::with_capacity(checkpoints.len());
    for (i, path) in checkpoints.iter().enumerate() {
        let h = heights
            .as_ref()
            .map(|h| h[i])
            .or_else(|| height_from_name(path));
        cks.push(node::read_checkpoint_file(path, coin, scale, h).map_err(err)?);
    }
    let from = cks[0]
        .height
        .checked_add(1)
        .ok_or_else(|| PyValueError::new_err("no block can follow the seed checkpoint"))?;
    let mut reader = NodeReader::new(coin, scale).blocks(Some(from), to_block);
    // With an end block, read through check::WindowReader: each block of
    // the window once and in order, so a restarted node's repeated blocks
    // load; without one, files are read as given.
    let open = |files: &[PathBuf]| -> PyResult<Box<dyn std::io::BufRead>> {
        Ok(match to_block {
            Some(to) => Box::new(WindowReader::new(files, from, to).into_buf_read()),
            None => node::open_many(files).map_err(err)?,
        })
    };
    if let Some(st) = statuses {
        reader = reader.statuses(open(&st)?).map_err(err)?;
    }
    let (mut data, mut paid_heights) = reader
        .read_with_paid_heights(open(&diffs)?, open(&fills)?)
        .map_err(err)?;
    let (window, r) = node::verified_replay(&data, &cks, ReplayConfig::default()).map_err(err)?;
    let seed = window.into_replay().into_book();
    // The verified replay ends at the last checkpoint compared; blocks
    // after it were never checked, so the session leaves them out too.
    let mut events = data.events;
    let kept = events.partition_point(|e| e.block.is_some_and(|b| b <= r.verified_to));
    if kept < events.len() {
        events.truncate(kept);
        // Ranks refer to window-local event sequence numbers.
        data.paid_takers.retain(|p| p.last_seq < kept as u64);
        data.paid_takers.shrink_to_fit();
        // Do not charge sweep preflight for a discarded archive suffix.
        events.shrink_to_fit();
    }
    let covered = paid_heights.partition_point(|h| *h <= r.verified_to);
    if covered < paid_heights.len() {
        paid_heights.truncate(covered);
        data.paid_taker_blocks.truncate(covered);
        paid_heights.shrink_to_fit();
        data.paid_taker_blocks.shrink_to_fit();
    }
    Ok(Session {
        seams: None,
        end: None,
        node_bounds: Some((cks[0].height, r.verified_to)),
        statuses_given: reader.has_status_lines(),
        paid: Some(Arc::new(data.paid_taker_blocks)),
        paid_takers: Arc::new(data.paid_takers),
        paid_heights: Arc::new(paid_heights),
        events: Arc::new(events),
        seed,
        cfg: ReplayConfig {
            check_heights: false,
            ..ReplayConfig::default()
        },
        scale,
        px_div: divisor(scale.px_decimals),
        sz_div: divisor(scale.sz_decimals),
        report: vec![
            ("blocks", r.blocks),
            ("blocks_with_events", r.blocks_with_events),
            ("events", r.events),
            ("seeds", r.seeds),
            ("checkpoints_checked", r.checkpoints_checked),
            (
                "verified_to",
                usize::try_from(r.verified_to).unwrap_or(usize::MAX),
            ),
            ("blocks_unchecked", r.blocks_unchecked),
            ("insert_before", r.insert_before),
            ("fills", r.fills),
            ("fills_unmatched", r.fills_unmatched),
            ("fills_off_book", r.fills_off_book),
            ("resizes", r.resizes),
            ("resizes_reduce_only", r.resizes_reduce_only),
            ("adds_tif_guessed", r.adds_tif_guessed),
            ("priority_fills", r.priority_fills),
            ("removes_unexplained", r.removes_unexplained),
        ],
    })
}

fn cost_value(
    book: &Book,
    scale: Scale,
    request: &hyperghost::execution_cost::Request,
    stamp: Option<Stamp>,
) -> PyResult<serde_json::Value> {
    let mut value =
        hyperghost::execution_cost::walk(book, scale, request).map_err(PyValueError::new_err)?;
    value["time_ns"] = serde_json::json!(stamp.map(|s| s.ts_ns.to_string()));
    value["block"] = serde_json::json!(stamp.and_then(|s| s.height));
    Ok(value)
}

#[allow(clippy::cast_precision_loss)]
#[pymethods]
impl Session {
    /// Estimate retained buffers for sweep preflight on node sessions.
    fn node_buffer_bytes(&self) -> usize {
        self.seed.heap_bytes()
            + self.events.capacity() * size_of::<Event>()
            + self.paid_heights.capacity() * size_of::<u64>()
            + self.paid_takers.capacity() * size_of::<PaidTaker>()
            + self
                .paid
                .as_ref()
                .map_or(0, |p| p.capacity() * size_of::<u64>())
    }

    fn holdout_json(&self, seed: u64, count: usize, unknown_is_cancel: bool) -> PyResult<String> {
        tools::trace(self, seed, count, unknown_is_cancel)
    }

    /// Use exactly the same grid and tolerance as strategy submission.
    fn size_units(&self, size: f64) -> PyResult<(u64, u32)> {
        Ok((units(size, self.sz_div, "size")?, self.scale.sz_decimals))
    }

    fn cost_json(
        &self,
        options: &str,
        block: Option<u64>,
        time_ns: Option<u64>,
    ) -> PyResult<String> {
        let (book, stamp) = self.rebuilt(block, time_ns)?;
        Ok(cost_value(&book, self.scale, &tools::parse(options)?, stamp)?.to_string())
    }

    #[getter]
    fn seams(&self) -> Option<(u64, u64)> {
        self.seams
    }

    /// This window without its events: what is left to know of it once it
    /// has been replayed, the book to carry over the next seam included.
    fn without_events(&self) -> Self {
        Self {
            seams: self.seams,
            end: self.end.clone(),
            node_bounds: self.node_bounds,
            statuses_given: self.statuses_given,
            events: Arc::default(),
            paid: self.paid.as_ref().map(|_| Arc::default()),
            paid_takers: Arc::default(),
            paid_heights: Arc::default(),
            seed: Book::with_capacity(0, 0),
            cfg: self.cfg,
            scale: self.scale,
            px_div: self.px_div,
            sz_div: self.sz_div,
            report: self.report.clone(),
        }
    }

    #[getter]
    fn node_bounds(&self) -> Option<(u64, u64)> {
        self.node_bounds
    }

    fn cost_times_json(&self, py: Python<'_>, options: &str, times: Vec<u64>) -> PyResult<String> {
        py.detach(|| cost_series::by_time(self, options, times))
    }

    fn cost_series_json(
        &self,
        py: Python<'_>,
        options: &str,
        blocks: Vec<u64>,
    ) -> PyResult<String> {
        py.detach(|| cost_series::series(self, options, blocks))
    }

    /// Oids of `coin` placed by `users` in the diff files, within the
    /// blocks of this session (ROADMAP M29).
    fn own_oids_of_users(
        &self,
        diffs: Vec<PathBuf>,
        coin: &str,
        users: Vec<String>,
    ) -> PyResult<Vec<u64>> {
        let from = self.events.first().and_then(|e| e.block);
        let to = self.events.last().and_then(|e| e.block);
        let r = node::open_many(&diffs).map_err(err)?;
        let mut v: Vec<u64> = hyperghost::own::oids_of_users(r, coin, &users, from, to)
            .map_err(err)?
            .into_iter()
            .collect();
        v.sort_unstable();
        Ok(v)
    }

    /// Replay `oids` as twins at k = 1..=max_k and compare with their real
    /// fills; the report as JSON (ROADMAP M29).
    ///
    /// `diffs` are the raw diff files and `coin` their coin: with send
    /// times, they give the chain clock the times are placed by.
    #[pyo3(signature = (oids, sent, max_k = 6, diffs = Vec::new(), coin = ""))]
    fn own_orders(
        &self,
        oids: Vec<u64>,
        sent: Vec<(u64, u64, Option<u64>)>,
        max_k: u64,
        diffs: Vec<PathBuf>,
        coin: &str,
    ) -> PyResult<String> {
        let clock = if sent.is_empty() || diffs.is_empty() {
            None
        } else {
            let r = node::open_many(&diffs).map_err(err)?;
            let none = std::collections::HashSet::<u64>::new();
            let scan = hyperghost::order_latency::scan(r, None, coin, &none).map_err(err)?;
            Some(scan.chain_clock(None))
        };
        let oids: std::collections::HashSet<u64> = oids.into_iter().collect();
        let sent: std::collections::HashMap<u64, hyperghost::own::Sent> = sent
            .into_iter()
            .map(|(oid, place_ns, cancel_ns)| {
                (
                    oid,
                    hyperghost::own::Sent {
                        place_ns,
                        cancel_ns,
                    },
                )
            })
            .collect();
        let rep = hyperghost::own::own_orders_unverified_with_paid_heights(
            &self.seed,
            &self.events,
            self.cfg,
            self.scale,
            &oids,
            &sent,
            clock.as_ref(),
            self.paid.as_ref().map(|_| self.paid_heights.as_slice()),
            hyperghost::own::OwnConfig {
                max_k: max_k.max(1),
            },
        )
        .map_err(err)?;
        serde_json::to_string(&rep).map_err(err)
    }

    fn depth_samples(
        &self,
        py: Python<'_>,
        blocks: usize,
        levels: usize,
        every: usize,
    ) -> PyResult<depth::Samples> {
        py.detach(|| depth::Samples::new(self, blocks, levels, every))
    }

    /// Reconciliation counts.
    fn report<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let d = PyDict::new(py);
        for (k, v) in &self.report {
            d.set_item(k, v)?;
        }
        Ok(d)
    }

    /// Bounds of the retained events, which can end before the input does.
    fn event_bounds(&self) -> Option<(Option<u64>, u64, Option<u64>, u64)> {
        let first = self.events.first()?;
        let last = self.events.last()?;
        Some((first.block, first.ts_ns, last.block, last.ts_ns))
    }

    /// A bounded slice of the joined events, or the entire session.
    #[pyo3(signature=(offset=0, limit=None))]
    fn events<'py>(
        &self,
        py: Python<'py>,
        offset: usize,
        limit: Option<usize>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let tail = self.events.get(offset..).unwrap_or_default();
        let ev = &tail[..limit.unwrap_or(tail.len()).min(tail.len())];
        let n = ev.len();
        let (mut ts, mut seq, mut oid) = (
            Vec::with_capacity(n),
            Vec::with_capacity(n),
            Vec::with_capacity(n),
        );
        let (mut side, mut px, mut kind) = (
            Vec::with_capacity(n),
            Vec::with_capacity(n),
            Vec::with_capacity(n),
        );
        let (mut before, mut after, mut class) = (
            Vec::with_capacity(n),
            Vec::with_capacity(n),
            Vec::with_capacity(n),
        );
        let mut reason: Vec<Option<&str>> = Vec::with_capacity(n);
        let mut height: Vec<Option<u64>> = Vec::with_capacity(n);
        let mut ahead_of: Vec<Option<u64>> = Vec::with_capacity(n);
        let sz = |s: hyperghost::Sz| s.0 as f64 / self.sz_div;
        for e in ev {
            ts.push(e.ts_ns);
            height.push(e.block);
            seq.push(e.seq);
            oid.push(e.oid);
            side.push(columns::side_name(e.side));
            px.push(e.px.0 as f64 / self.px_div);
            ahead_of.push(match e.kind {
                EventKind::Add { insert_before, .. } => insert_before,
                _ => None,
            });
            let (b, a, r) = match e.kind {
                EventKind::Add { sz: s, .. } => (None, Some(sz(s)), None),
                EventKind::Fill { before, after } | EventKind::Resize { before, after } => {
                    (Some(sz(before)), Some(sz(after)), None)
                }
                EventKind::Remove { reason } => (None, None, Some(columns::reason_name(reason))),
            };
            kind.push(columns::kind_name(&e.kind));
            before.push(b);
            after.push(a);
            reason.push(r);
            class.push(columns::class_name(e.class));
        }
        let d = PyDict::new(py);
        d.set_item("ts_ns", ts)?;
        d.set_item("height", height)?;
        d.set_item("seq", seq)?;
        d.set_item("oid", oid)?;
        d.set_item("side", side)?;
        d.set_item("px", px)?;
        d.set_item("kind", kind)?;
        d.set_item("size_before", before)?;
        d.set_item("size_after", after)?;
        d.set_item("remove_reason", reason)?;
        d.set_item("class", class)?;
        d.set_item("insert_before", ahead_of)?;
        Ok(d)
    }

    /// Event clocks were checked in order on load.
    #[getter]
    fn _wide_clock(&self) -> bool {
        self.events
            .last()
            .is_some_and(|e| i64::try_from(e.ts_ns).is_err())
    }

    /// Choose one type per ID column before yielding any slice. An
    /// insert-before target can come from the seed rather than an event.
    #[getter]
    fn _wide_event_ids(&self, py: Python<'_>) -> (bool, bool) {
        py.detach(|| {
            let (mut oid, mut ahead) = (false, false);
            for e in self.events.iter() {
                oid |= i64::try_from(e.oid).is_err();
                if let EventKind::Add {
                    insert_before: Some(id),
                    ..
                } = e.kind
                {
                    ahead |= i64::try_from(id).is_err();
                }
            }
            (oid, ahead)
        })
    }

    /// The rows of [`Session::events`] as raw column bytes, for a table
    /// built without a Python object per value: `(rows, columns)`, each
    /// column `(name, kind, words, bytes)`, with no bytes for a column that
    /// no row fills.
    ///
    /// `None` when the lists serve better: for fewer than `min_rows` rows,
    /// which the lists build at a lower fixed cost, and for a value the
    /// bytes cannot carry (see [`columns::pack`]).
    #[pyo3(signature=(offset=0, limit=None, min_rows=0))]
    fn events_raw<'py>(
        &self,
        py: Python<'py>,
        offset: usize,
        limit: Option<usize>,
        min_rows: usize,
    ) -> PyResult<Option<(usize, Bound<'py, PyList>)>> {
        let tail = self.events.get(offset..).unwrap_or_default();
        let ev = &tail[..limit.unwrap_or(tail.len()).min(tail.len())];
        if ev.len() < min_rows {
            return Ok(None);
        }
        let lens = columns::COLUMNS.map(|(_, kind)| kind.width() * ev.len());
        let mut filled = None;
        let bytes = bytes_filled(py, &lens, &mut |buffers| {
            filled = py.detach(|| columns::pack(ev, self.px_div, self.sz_div, buffers));
        })?;
        let Some(filled) = filled else {
            return Ok(None);
        };
        let out = PyList::empty(py);
        for (((name, kind), bytes), filled) in columns::COLUMNS.into_iter().zip(bytes).zip(filled) {
            let words = PyTuple::new(py, kind.words())?;
            out.append((name, kind.word(), words, filled.then_some(bytes)))?;
        }
        Ok(Some((ev.len(), out)))
    }

    /// Project maker fills in event order. Subtract in lots before
    /// converting so a partial fill cannot round below a whole lot.
    #[allow(clippy::type_complexity)]
    fn maker_fills(&self, py: Python<'_>) -> Vec<(u64, u64, &'static str, f64, f64)> {
        py.detach(|| {
            self.events
                .iter()
                .filter_map(|e| {
                    let EventKind::Fill { before, after } = e.kind else {
                        return None;
                    };
                    let lots = i128::from(before.0) - i128::from(after.0);
                    let size = lots as f64 / self.sz_div;
                    Some((
                        e.ts_ns,
                        e.oid,
                        side_name(e.side),
                        e.px.0 as f64 / self.px_div,
                        size,
                    ))
                })
                .collect()
        })
    }

    /// Run a Python strategy over the replay with hypothetical orders.
    ///
    /// On Oxford data the seed book holds only the pre-window orders that
    /// some event inside the window later touches (fill, cancel or
    /// resize), so the `Context` book, best prices and sizes and the size
    /// ahead in `resting` are conditioned on future events: each seed order
    /// is touched at least once in the window. Node data seeds from a
    /// checkpoint listing every resting order; use it for strategy
    /// research (`hyperghost::strategy::Strategy`, "Look-ahead in Oxford
    /// seeds").
    ///
    /// Simulated orders pay no priority fee unless `alo_rate` is nonzero,
    /// which needs `alo_rates`: then every fresh post-only order that
    /// rests pays it at placement, filled or not.
    #[pyo3(signature = (strategy, latency = 1, cancel_timing = "before_takers", maker_fee = 0.0, taker_fee = 0.0, impact = false, alo_rate = 0, alo_rates = None, risk = false, taker_rate = 0, hype_px = None, flow = "shared", delays = None, seed = 0))]
    #[allow(clippy::too_many_arguments)] // the Python keyword arguments
    fn simulate<'py>(
        &self,
        py: Python<'py>,
        strategy: Bound<'py, PyAny>,
        latency: u64,
        cancel_timing: &str,
        maker_fee: f64,
        taker_fee: f64,
        impact: bool,
        alo_rate: u64,
        alo_rates: Option<PyRef<'py, AloRates>>,
        risk: bool,
        taker_rate: u64,
        hype_px: Option<f64>,
        flow: &str,
        delays: Option<PyRef<'py, NativeDelays>>,
        seed: u64,
    ) -> PyResult<Bound<'py, PyDict>> {
        let sim = self.new_sim(
            latency,
            cancel_timing,
            maker_fee,
            taker_fee,
            impact,
            alo_rate,
            alo_rates.as_deref(),
            taker_rate,
            hype_px,
            flow,
            delays.as_deref().map(|d| (d, seed)),
        )?;
        let adapter = PyStrategy {
            obj: strategy,
            px_div: self.px_div,
            sz_div: self.sz_div,
            err: None,
        };
        let mut runner = Runner::new(sim, adapter);
        let fees = Fees {
            maker: maker_fee,
            taker: taker_fee,
        };
        let mut risk = risk.then(risk::Risk::default);
        let mut heights = Vec::new();
        while let Some(b) = runner.step() {
            let block = b.map_err(err)?;
            // A step appends only this block's fills. Record their chain
            // heights here so we never have to rescan the event tape.
            heights.resize(runner.sim().fills().len(), block.height);
            if runner.strategy().err.is_some() {
                break;
            }
            if let Some(summary) = &mut risk {
                summary
                    .observe(self, runner.sim(), fees)
                    .map_err(PyValueError::new_err)?;
            }
        }
        let (sim, adapter) = runner.into_parts();
        if let Some(e) = adapter.err {
            return Err(e);
        }
        self.sim_result(py, &sim, fees, risk.as_ref(), heights)
    }

    /// One observation per eligible add, measured immediately after priority
    /// insertion. Sum lots before converting to display units so equal
    /// queues stay tied regardless of how many orders make up each one.
    #[pyo3(signature = (horizon, *, fractional=false))]
    fn queue_observations(
        &self,
        py: Python<'_>,
        horizon: u64,
        fractional: bool,
    ) -> PyResult<(Vec<f64>, Vec<bool>)> {
        py.detach(|| {
            let end = self
                .events
                .iter()
                .map(|e| e.ts_ns)
                .max()
                .ok_or_else(|| PyValueError::new_err("the replay has no events"))?;
            // A fractional horizon extends beyond the last whole
            // nanosecond on which a fill can count.
            let covered = |elapsed| elapsed > horizon || (!fractional && elapsed == horizon);
            // Only a live add can own a fill. Removal retires the observation
            // even if the same ID returns within the horizon.
            let mut pending = std::collections::HashMap::<u64, (usize, u64)>::new();
            let mut book = self.seed.clone();
            let mut ahead = Vec::new();
            let mut filled = Vec::new();
            for e in self.events.iter() {
                book.apply(e).map_err(err)?;
                let size = match e.kind {
                    EventKind::Fill { .. } => {
                        if let Some((i, start)) = pending.remove(&e.oid) {
                            filled[i] = (start..=start + horizon).contains(&e.ts_ns);
                        }
                        continue;
                    }
                    EventKind::Remove { .. } => {
                        pending.remove(&e.oid);
                        continue;
                    }
                    EventKind::Add { sz, insert_before } if covered(end - e.ts_ns) => {
                        if insert_before.is_none() {
                            // A tail add has the entire previous level ahead.
                            book.level(e.side, e.px).expect("just added").total - sz.0
                        } else {
                            book.queue_ahead(e.oid).expect("just added").0
                        }
                    }
                    _ => continue,
                };
                ahead.push(size as f64 / self.sz_div);
                pending.insert(e.oid, (filled.len(), e.ts_ns));
                filled.push(false);
            }
            Ok((ahead, filled))
        })
    }

    /// Distribution of post-only priority rates over this replay, as JSON
    /// (`hyperghost::priority::distribution`).
    fn priority_fees(&self, rates: PyRef<'_, AloRates>) -> PyResult<String> {
        let replay = Replay::new(self.seed.clone(), self.events.as_slice(), self.cfg);
        let d = hyperghost::priority::distribution(replay, &rates.inner).map_err(err)?;
        Ok(d.to_json().to_string())
    }

    /// Every resting order after the block, best price first, queue order
    /// kept: side, px, sz, oid, level (0 = best), place (0 = front),
    /// size_ahead; plus the last block's height and time.
    #[pyo3(signature = (block = None, time_ns = None))]
    fn book_at<'py>(
        &self,
        py: Python<'py>,
        block: Option<u64>,
        time_ns: Option<u64>,
    ) -> PyResult<(Bound<'py, PyDict>, Option<u64>, Option<u64>)> {
        let (book, stamp) = self.rebuilt(block, time_ns)?;
        let snap = book.snapshot();
        let (mut side, mut px, mut sz, mut oid) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut level, mut place, mut ahead) = (Vec::new(), Vec::new(), Vec::new());
        for (name, levels) in [("bid", &snap.bids), ("ask", &snap.asks)] {
            for (l, (p, orders)) in levels.iter().enumerate() {
                let mut before = 0_u64;
                for (k, (o, s)) in orders.iter().enumerate() {
                    side.push(name);
                    px.push(p.0 as f64 / self.px_div);
                    sz.push(s.0 as f64 / self.sz_div);
                    oid.push(*o);
                    level.push(l as u64);
                    place.push(k as u64);
                    ahead.push(before as f64 / self.sz_div);
                    before += s.0;
                }
            }
        }
        let d = PyDict::new(py);
        d.set_item("side", side)?;
        d.set_item("px", px)?;
        d.set_item("sz", sz)?;
        d.set_item("oid", oid)?;
        d.set_item("level", level)?;
        d.set_item("place", place)?;
        d.set_item("size_ahead", ahead)?;
        Ok((d, stamp.and_then(|s| s.height), stamp.map(|s| s.ts_ns)))
    }

    /// Node events already follow block order. Avoid constructing a whole
    /// DataFrame (including every event column) to get the active heights.
    fn _active_heights(&self) -> PyResult<Vec<u64>> {
        let mut out = Vec::new();
        for e in self.events.iter() {
            let h = e
                .block
                .ok_or_else(|| PyValueError::new_err("node tape required"))?;
            if out.last() != Some(&h) {
                out.push(h);
            }
        }
        Ok(out)
    }

    /// Consume one journal observation at a time. Pull the next row only
    /// after comparing this one, so later bad rows cannot mask a mismatch.
    fn _first_book_mismatch(&self, observations: &Bound<'_, PyAny>) -> PyResult<Option<usize>> {
        let (mut prev, end) = self
            .node_bounds
            .ok_or_else(|| PyValueError::new_err("node tape required"))?;
        let py = observations.py();
        let mut replay = Replay::new(self.seed.clone(), &self.events, self.cfg);
        for (i, row) in observations.try_iter()?.enumerate() {
            let (height, depth, expected): (u64, usize, Bound<'_, PyAny>) = row?.extract()?;
            if !(prev..=end).contains(&height) {
                return Err(PyValueError::new_err(
                    "unordered or unverified journal height",
                ));
            }
            snapshot::advance_through_unverified(&mut replay, At::Block(height)).map_err(err)?;
            prev = height;
            let actual = PyList::empty(py);
            for l in snapshot::l2(replay.book(), depth) {
                let level = (
                    if l.side == Side::Bid { "bid" } else { "ask" },
                    l.px.0 as f64 / self.px_div,
                    l.sz.0 as f64 / self.sz_div,
                    l.orders,
                );
                actual.append(level.into_pyobject(py)?.to_list())?;
            }
            if !actual.eq(expected)? {
                return Ok(Some(i));
            }
        }
        Ok(None)
    }

    /// The best `depth` levels per side after the block: side, px, sz,
    /// orders.
    #[pyo3(signature = (depth, block = None, time_ns = None))]
    fn l2_at<'py>(
        &self,
        py: Python<'py>,
        depth: usize,
        block: Option<u64>,
        time_ns: Option<u64>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let (book, _) = self.rebuilt(block, time_ns)?;
        let levels = snapshot::l2(&book, depth);
        let d = PyDict::new(py);
        d.set_item(
            "side",
            levels
                .iter()
                .map(|l| if l.side == Side::Bid { "bid" } else { "ask" })
                .collect::<Vec<_>>(),
        )?;
        d.set_item(
            "px",
            levels
                .iter()
                .map(|l| l.px.0 as f64 / self.px_div)
                .collect::<Vec<_>>(),
        )?;
        d.set_item(
            "sz",
            levels
                .iter()
                .map(|l| l.sz.0 as f64 / self.sz_div)
                .collect::<Vec<_>>(),
        )?;
        d.set_item(
            "orders",
            levels.iter().map(|l| l.orders).collect::<Vec<_>>(),
        )?;
        Ok(d)
    }

    /// Write the book after the block as a node L4 checkpoint file
    /// (`compute-l4-snapshots` format; gzip if the path ends in `.gz`).
    /// Returns the last block's height, if the data has heights.
    #[pyo3(signature = (path, coin, block = None, time_ns = None))]
    fn save_l4(
        &self,
        path: PathBuf,
        coin: &str,
        block: Option<u64>,
        time_ns: Option<u64>,
    ) -> PyResult<Option<u64>> {
        let (book, stamp) = self.rebuilt(block, time_ns)?;
        let f = std::fs::File::create(&path).map_err(err)?;
        if path.extension().is_some_and(|e| e == "gz") {
            let mut gz = flate2::write::GzEncoder::new(f, flate2::Compression::default());
            snapshot::write_l4(&mut gz, &book, coin, self.scale).map_err(err)?;
            gz.finish().map_err(err)?;
        } else {
            let mut w = std::io::BufWriter::new(f);
            snapshot::write_l4(&mut w, &book, coin, self.scale).map_err(err)?;
        }
        Ok(stamp.and_then(|s| s.height))
    }

    /// Write the whole replay as an hftbacktest L3 (market-by-order) `.npy`
    /// feed. Returns the export report.
    #[pyo3(signature = (path, feed_latency_ns = 0))]
    fn save_hftbacktest<'py>(
        &self,
        py: Python<'py>,
        path: PathBuf,
        feed_latency_ns: i64,
    ) -> PyResult<Bound<'py, PyDict>> {
        let mut c = hftbacktest::Converter::new(&self.seed, self.scale, feed_latency_ns);
        let mut out = Vec::new();
        c.push_checked(&self.events, &mut out).map_err(err)?;
        let r = c.finish(&mut out);
        hftbacktest::save_npy(&path, &out).map_err(err)?;
        report_dict(py, &r)
    }

    /// Project only the positive best quotes needed by mark-based studies.
    #[pyo3(signature = (last, with_times))]
    fn _marks(
        &self,
        py: Python<'_>,
        mut last: Option<f64>,
        with_times: bool,
    ) -> PyResult<(Vec<u64>, Vec<Option<f64>>)> {
        py.detach(|| {
            let mut book = self.seed.clone();
            let mut times = Vec::new();
            let mut mids = Vec::new();
            let mut pos = 0;
            while let Some(b) = next_block(&self.events, pos, mids.len() as u64) {
                for e in &self.events[b.start..b.end] {
                    book.apply(e)
                        .map_err(|error| err(format!("event {}: {error}", e.seq)))?;
                }
                let best = |side| {
                    book.levels_best_first(side)
                        .find(|(_, level)| level.total > 0)
                        .map(|(price, _)| price.0 as f64 / self.px_div)
                };
                if let (Some(bid), Some(ask)) = (best(Side::Bid), best(Side::Ask))
                    && bid != 0.0
                    && ask != 0.0
                    && bid < ask
                {
                    last = Some(bid.midpoint(ask));
                }
                if with_times {
                    times.push(b.ts_ns);
                }
                mids.push(last);
                pos = b.end;
            }
            Ok((times, mids))
        })
    }

    /// Iterate the replay block by block; each item is up to `chunk` rows,
    /// one per block, with the top `depth` levels after the block.
    #[pyo3(signature = (depth = 1, chunk = 10_000))]
    fn replay(&self, depth: usize, chunk: usize) -> PyResult<ReplayIter> {
        if chunk == 0 {
            return Err(PyValueError::new_err("chunk must be positive"));
        }
        Ok(ReplayIter {
            book: self.seed.clone(),
            events: Arc::clone(&self.events),
            pos: 0,
            index: 0,
            depth,
            chunk,
            px_div: self.px_div,
            sz_div: self.sz_div,
        })
    }
}

fn tif_name(t: Tif) -> &'static str {
    match t {
        Tif::Alo => "alo",
        Tif::Gtc => "gtc",
        Tif::Ioc => "ioc",
    }
}

fn side_name(s: Side) -> &'static str {
    match s {
        Side::Bid => "bid",
        Side::Ask => "ask",
    }
}

fn status_name(s: Status) -> &'static str {
    match s {
        Status::Pending => "pending",
        Status::Resting => "resting",
        Status::Filled => "filled",
        Status::Canceled => "canceled",
        Status::Expired => "expired",
        Status::Rejected => "rejected",
        Status::NotModified => "not_modified",
    }
}

/// A price or size in coin units, as an exact count of units of
/// `1 / div`. Raises unless it is on that grid.
pub(crate) fn units(v: f64, div: f64, what: &str) -> PyResult<u64> {
    let x = v * div;
    let r = x.round();
    if !x.is_finite() || r <= 0.0 || (x - r).abs() > 1e-6 || r >= 9.0e15 {
        return Err(PyValueError::new_err(format!(
            "{what} {v} is not a positive multiple of {}",
            1.0 / div
        )));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(r as u64)
}

/// `hyperghost::delays::Delays`; `hyperghost.delays.Delays` wraps it.
#[pyclass(frozen)]
struct NativeDelays {
    inner: Arc<Delays>,
}

fn delayed_action(name: &str) -> PyResult<Action> {
    Action::from_name(name)
        .ok_or_else(|| PyValueError::new_err(format!("no such action: {name:?}")))
}

#[pymethods]
impl NativeDelays {
    #[new]
    fn new(
        samples: Vec<(u64, String, u64)>,
        run_ns: u64,
        cancel: Option<u64>,
        alo: Option<u64>,
        taker: Option<u64>,
    ) -> PyResult<Self> {
        let blocks = |k: u64| {
            NonZeroU64::new(k)
                .ok_or_else(|| PyValueError::new_err("a delay must be at least 1 block"))
        };
        let samples = samples
            .into_iter()
            .map(|(sent_ns, action, k)| {
                Ok(Sample {
                    sent_ns,
                    action: delayed_action(&action)?,
                    blocks: blocks(k)?,
                })
            })
            .collect::<PyResult<Vec<_>>>()?;
        let fixed = [
            cancel.map(blocks).transpose()?,
            alo.map(blocks).transpose()?,
            taker.map(blocks).transpose()?,
        ];
        let run_ns = NonZeroU64::new(run_ns)
            .ok_or_else(|| PyValueError::new_err("a stretch must be longer than 0"))?;
        let d = Delays::measured(samples, run_ns, fixed).map_err(PyValueError::new_err)?;
        Ok(Self { inner: Arc::new(d) })
    }

    fn is_random(&self) -> bool {
        self.inner.is_random()
    }

    fn quantile(&self, action: &str, p: f64) -> PyResult<u64> {
        Ok(self.inner.quantile(delayed_action(action)?, p).get())
    }

    fn draw(&self, seed: u64, now_ns: u64, action: &str) -> PyResult<u64> {
        let a = delayed_action(action)?;
        Ok(self.inner.draw(seed, now_ns, a).get())
    }
}

enum PyAction {
    Submit(Side, Px, Sz, Tif),
    Cancel(OrderId),
    Modify(OrderId, Px, Sz),
}

/// What a Python strategy sees in one call, and the actions it takes.
/// Actions run in the order they are taken, after the call returns; each
/// takes effect `latency` blocks later. A Context kept after its call
/// still shows what that call saw and refuses actions. On Oxford data the
/// book it shows includes seed orders chosen by later events (see
/// `Session::simulate`).
#[pyclass(frozen)]
struct Context {
    /// Running count of the block just applied; None before the first block.
    #[pyo3(get)]
    block: Option<u64>,
    /// Block time in ns; None before the first block.
    #[pyo3(get)]
    ts_ns: Option<u64>,
    /// Best bid price, or None.
    #[pyo3(get)]
    best_bid: Option<f64>,
    /// Best ask price, or None.
    #[pyo3(get)]
    best_ask: Option<f64>,
    /// Size at the best bid.
    #[pyo3(get)]
    bid_size: Option<f64>,
    /// Size at the best ask.
    #[pyo3(get)]
    ask_size: Option<f64>,
    /// Fills since the last call: (order_id, px, sz, "maker" or "taker").
    #[pyo3(get)]
    fills: Vec<(u32, f64, f64, &'static str)>,
    /// Total lots filled in this callback, before conversion to coin units.
    #[pyo3(get)]
    _filled_lots: u128,
    /// Resting orders: order_id to (side, px, remaining, size ahead).
    #[pyo3(get)]
    resting: std::collections::BTreeMap<u32, (&'static str, f64, f64, f64)>,
    /// Open orders: order_id to "pending" (not yet in its block) or
    /// "resting". Orders submitted in this call are not in it.
    #[pyo3(get)]
    open: std::collections::BTreeMap<u32, &'static str>,
    px_div: f64,
    sz_div: f64,
    // A saved snapshot can be collected on any Python thread. Only the
    // callback thread may enqueue actions, and only until it returns.
    owner: std::thread::ThreadId,
    commands: Mutex<Commands>,
}

struct Commands {
    next_id: u32,
    known: u32,
    actions: Vec<PyAction>,
    /// The call this was made for has returned and its actions are taken.
    /// One added now would never run, and its id would be another order's.
    returned: bool,
}

impl Context {
    fn commands(&self) -> PyResult<MutexGuard<'_, Commands>> {
        if self.owner != std::thread::current().id() {
            return Err(PyValueError::new_err(
                "actions must run on the strategy callback thread",
            ));
        }
        let commands = self.commands.lock().map_err(err)?;
        if commands.returned {
            return Err(PyValueError::new_err(
                "this Context is from a call that has returned: \
                 act on the one passed to the current call",
            ));
        }
        Ok(commands)
    }
}

impl Commands {
    fn known(&self, id: u32) -> PyResult<OrderId> {
        if id < self.known {
            Ok(OrderId(id))
        } else {
            Err(PyValueError::new_err(format!(
                "order {id} has not been submitted"
            )))
        }
    }

    fn new_id(&mut self) -> PyResult<u32> {
        let id = self.next_id;
        self.next_id = id
            .checked_add(1)
            .ok_or_else(|| PyValueError::new_err("too many orders"))?;
        self.known = self.next_id;
        Ok(id)
    }
}

// Python booleans convert to both integer order IDs and floating-point
// order amounts. Refuse them before an action can reserve a replacement ID.
fn action_amount(value: &Bound<'_, PyAny>) -> PyResult<f64> {
    if value.is_instance_of::<pyo3::types::PyBool>() {
        return Err(pyo3::exceptions::PyTypeError::new_err(
            "price and size cannot be bool",
        ));
    }
    value.extract()
}

fn action_id(value: &Bound<'_, PyAny>) -> PyResult<u32> {
    if value.is_instance_of::<pyo3::types::PyBool>() {
        return Err(pyo3::exceptions::PyTypeError::new_err(
            "order_id cannot be bool",
        ));
    }
    value.extract()
}

#[pymethods]
impl Context {
    /// Submit an order: side "bid" or "ask", price and size in coin units,
    /// tif "alo", "gtc" or "ioc". Returns its order id.
    #[pyo3(signature = (side, px, sz, tif = "alo"))]
    fn submit(
        &self,
        side: &str,
        #[pyo3(from_py_with = action_amount)] px: f64,
        #[pyo3(from_py_with = action_amount)] sz: f64,
        tif: &str,
    ) -> PyResult<u32> {
        let mut commands = self.commands()?;
        let side = match side {
            "bid" => Side::Bid,
            "ask" => Side::Ask,
            _ => return Err(PyValueError::new_err("side must be bid or ask")),
        };
        let tif = match tif {
            "alo" => Tif::Alo,
            "gtc" => Tif::Gtc,
            "ioc" => Tif::Ioc,
            _ => return Err(PyValueError::new_err("tif must be alo, gtc or ioc")),
        };
        let px = Px(i64::try_from(units(px, self.px_div, "price")?).map_err(err)?);
        let sz = Sz(units(sz, self.sz_div, "size")?);
        let id = commands.new_id()?;
        commands.actions.push(PyAction::Submit(side, px, sz, tif));
        Ok(id)
    }

    /// Cancel an order.
    fn cancel(&self, #[pyo3(from_py_with = action_id)] order_id: u32) -> PyResult<()> {
        let mut commands = self.commands()?;
        let id = commands.known(order_id)?;
        commands.actions.push(PyAction::Cancel(id));
        Ok(())
    }

    /// Modify an order: cancel it and place a replacement of the same side
    /// and tif at `px` for `sz`, which goes to the back of its level.
    /// Returns the replacement's order id.
    fn modify(
        &self,
        #[pyo3(from_py_with = action_id)] order_id: u32,
        #[pyo3(from_py_with = action_amount)] px: f64,
        #[pyo3(from_py_with = action_amount)] sz: f64,
    ) -> PyResult<u32> {
        let mut commands = self.commands()?;
        let old = commands.known(order_id)?;
        let px = Px(i64::try_from(units(px, self.px_div, "price")?).map_err(err)?);
        let sz = Sz(units(sz, self.sz_div, "size")?);
        let id = commands.new_id()?;
        commands.actions.push(PyAction::Modify(old, px, sz));
        Ok(id)
    }
}

struct PyStrategy<'py> {
    obj: Bound<'py, PyAny>,
    px_div: f64,
    sz_div: f64,
    err: Option<PyErr>,
}

impl PyStrategy<'_> {
    #[allow(clippy::cast_precision_loss)]
    fn call(&mut self, ctx: &mut Ctx<'_, '_>, method: &str) -> PyResult<()> {
        let py = self.obj.py();
        let callback = match self.obj.getattr(method) {
            Ok(callback) => callback,
            Err(e) if e.is_instance_of::<pyo3::exceptions::PyAttributeError>(py) => return Ok(()),
            Err(e) => return Err(e),
        };
        let book = ctx.book();
        let top = |side| book.levels_best_first(side).find(|(_, l)| l.total > 0);
        let (bid, ask) = (top(Side::Bid), top(Side::Ask));
        let px = |p: Px| p.0 as f64 / self.px_div;
        let sz = |s: u64| s as f64 / self.sz_div;
        let n = u32::try_from(ctx.orders().len()).map_err(err)?;
        let mut resting = std::collections::BTreeMap::new();
        let mut open = std::collections::BTreeMap::new();
        for id in ctx.open_orders() {
            let o = ctx.order(id);
            open.insert(id.0, status_name(o.status));
            if let (Status::Resting, Some(q)) = (o.status, ctx.queue_position(id)) {
                resting.insert(
                    id.0,
                    (
                        side_name(o.side),
                        px(o.px),
                        sz(q.remaining.0),
                        sz(q.ahead.0),
                    ),
                );
            }
        }
        let view = Context {
            block: ctx.block().map(|b| b.index),
            ts_ns: ctx.block().map(|b| b.ts_ns),
            best_bid: bid.map(|(p, _)| px(p)),
            best_ask: ask.map(|(p, _)| px(p)),
            bid_size: bid.map(|(_, l)| sz(l.total)),
            ask_size: ask.map(|(_, l)| sz(l.total)),
            _filled_lots: ctx.new_fills().iter().map(|f| u128::from(f.sz.0)).sum(),
            fills: ctx
                .new_fills()
                .iter()
                .map(|f| {
                    let l = match f.liquidity {
                        Liquidity::Maker => "maker",
                        Liquidity::Taker => "taker",
                    };
                    (f.id.0, px(f.px), sz(f.sz.0), l)
                })
                .collect(),
            resting,
            open,
            px_div: self.px_div,
            sz_div: self.sz_div,
            owner: std::thread::current().id(),
            commands: Mutex::new(Commands {
                next_id: n,
                known: n,
                actions: Vec::new(),
                returned: false,
            }),
        };
        let view = Bound::new(py, view)?;
        let outcome = callback.call1((&view,));
        let actions = {
            let mut commands = view.get().commands.lock().map_err(err)?;
            commands.returned = true;
            std::mem::take(&mut commands.actions)
        };
        outcome?;
        for a in actions {
            match a {
                PyAction::Submit(side, p, s, tif) => {
                    ctx.submit(side, p, s, tif);
                }
                PyAction::Cancel(id) => ctx.cancel(id),
                PyAction::Modify(id, p, s) => {
                    ctx.modify(id, p, s);
                }
            }
        }
        Ok(())
    }

    fn guarded(&mut self, ctx: &mut Ctx<'_, '_>, method: &str) {
        if self.err.is_some() {
            return;
        }
        if let Err(e) = self.call(ctx, method) {
            self.err = Some(e);
        }
    }
}

impl Strategy for PyStrategy<'_> {
    fn on_start(&mut self, ctx: &mut Ctx<'_, '_>) {
        self.guarded(ctx, "on_start");
    }

    fn on_block(&mut self, ctx: &mut Ctx<'_, '_>) {
        self.guarded(ctx, "on_block");
    }
}

#[allow(clippy::cast_precision_loss)]
impl Session {
    /// Rebuild the book after block `height`, or after every block at or
    /// before `time_ns`.
    fn rebuilt(
        &self,
        height: Option<u64>,
        time_ns: Option<u64>,
    ) -> PyResult<(Book, Option<Stamp>)> {
        let at = match (height, time_ns) {
            (Some(h), None) => At::Block(h),
            (None, Some(t)) => At::TimeNs(t),
            _ => return Err(PyValueError::new_err("give exactly one of block or time")),
        };
        let r = Replay::new(self.seed.clone(), &self.events, self.cfg);
        snapshot::book_at_unverified(r, at).map_err(err)
    }

    /// A simulator over this window, options checked as `simulate` does.
    #[allow(clippy::too_many_arguments)]
    fn new_sim(
        &self,
        latency: u64,
        cancel_timing: &str,
        maker_fee: f64,
        taker_fee: f64,
        impact: bool,
        alo_rate: u64,
        alo_rates: Option<&AloRates>,
        taker_rate: u64,
        hype_px: Option<f64>,
        flow: &str,
        delays: Option<(&NativeDelays, u64)>,
    ) -> PyResult<Simulator<'_>> {
        if !maker_fee.is_finite() || !taker_fee.is_finite() {
            return Err(PyValueError::new_err("fee rates must be finite"));
        }
        if alo_rate > 0 && alo_rates.is_none() {
            return Err(PyValueError::new_err(
                "a post-only priority rate needs the rates others paid (alo_rates, from read_replica)",
            ));
        }
        if alo_rate > 100_000_000 || taker_rate > 100_000_000 {
            return Err(PyValueError::new_err("a priority rate is at most 100%"));
        }
        if hype_px.is_some_and(|p| !p.is_finite() || p <= 0.0) {
            return Err(PyValueError::new_err("hype_px must be a positive price"));
        }
        if taker_rate > 0 && self.paid.is_none() {
            return Err(PyValueError::new_err(
                "a taker priority rate needs node data: Oxford data is from before the fees",
            ));
        }
        let latency = NonZeroU64::new(latency)
            .ok_or_else(|| PyValueError::new_err("latency must be at least 1 block"))?;
        let cancel_timing = match cancel_timing {
            "before_takers" => CancelTiming::BeforeTakers,
            "after_takers" => CancelTiming::AfterTakers,
            other => {
                return Err(PyValueError::new_err(format!(
                    "cancel_timing must be before_takers or after_takers, not {other}"
                )));
            }
        };
        let flow = parse_flow(flow)?;
        if impact && flow == Flow::PerOrder {
            return Err(PyValueError::new_err(
                "impact mode always shares the flow: use flow=\"shared\", or impact=False",
            ));
        }
        // A Session exists only after load_oxford or load_node reconciled
        // this window.
        let replay = Replay::new(self.seed.clone(), self.events.as_slice(), self.cfg);
        let sim = Simulator::unverified(
            replay,
            SimConfig {
                latency,
                cancel_timing,
                flow,
                impact,
            },
        )
        .with_order_rules(self.scale);
        let sim = match delays {
            Some((d, seed)) => sim.with_delays(Arc::clone(&d.inner), seed),
            None => sim,
        };
        let sim = match &self.paid {
            Some(_) => sim.with_paid_taker_heights(self.paid_heights.iter().copied()),
            None => sim,
        };
        let sim = match &alo_rates {
            Some(r) => sim.with_alo_priority(alo_rate, r.inner.rate_map()),
            None => sim,
        };
        // A rate of 0 needs no ranks: it runs as if none were given.
        Ok(if taker_rate > 0 {
            sim.with_taker_priority(taker_rate, self.ranked_takers(alo_rates, hype_px))
        } else {
            sim
        })
    }

    /// The takers that paid, ranked by the rates read from `replica_cmds`
    /// or by their fees at a HYPE price.
    fn ranked_takers(&self, rates: Option<&AloRates>, hype_px: Option<f64>) -> Vec<RankedTaker> {
        ranked_takers(&self.paid_takers, rates.map(|r| &r.inner.ioc), hype_px)
    }

    fn sim_result<'py>(
        &self,
        py: Python<'py>,
        sim: &Simulator<'_>,
        fees: Fees,
        risk: Option<&risk::Risk>,
        fill_heights: Vec<Option<u64>>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let px = |p: Px| p.0 as f64 / self.px_div;
        let sz = |s: Sz| s.0 as f64 / self.sz_div;
        let out = PyDict::new(py);

        let f = PyDict::new(py);
        let fills = sim.fills();
        f.set_item("order_id", fills.iter().map(|x| x.id.0).collect::<Vec<_>>())?;
        f.set_item("block", fills.iter().map(|x| x.block).collect::<Vec<_>>())?;
        // Chain height of each fill's block (None for Oxford data): `block`
        // counts only the blocks that touch the coin.
        f.set_item("height", fill_heights)?;
        f.set_item("ts_ns", fills.iter().map(|x| x.ts_ns).collect::<Vec<_>>())?;
        f.set_item(
            "side",
            fills
                .iter()
                .map(|x| side_name(sim.order(x.id).side))
                .collect::<Vec<_>>(),
        )?;
        f.set_item("px", fills.iter().map(|x| px(x.px)).collect::<Vec<_>>())?;
        f.set_item("sz", fills.iter().map(|x| sz(x.sz)).collect::<Vec<_>>())?;
        f.set_item(
            "liquidity",
            fills
                .iter()
                .map(|x| match x.liquidity {
                    Liquidity::Maker => "maker",
                    Liquidity::Taker => "taker",
                })
                .collect::<Vec<_>>(),
        )?;
        out.set_item("fills", f)?;

        let o = PyDict::new(py);
        let orders = sim.orders();
        o.set_item("order_id", (0..orders.len()).collect::<Vec<_>>())?;
        o.set_item(
            "side",
            orders.iter().map(|x| side_name(x.side)).collect::<Vec<_>>(),
        )?;
        o.set_item("px", orders.iter().map(|x| px(x.px)).collect::<Vec<_>>())?;
        o.set_item("sz", orders.iter().map(|x| sz(x.sz)).collect::<Vec<_>>())?;
        o.set_item(
            "tif",
            orders.iter().map(|x| tif_name(x.tif)).collect::<Vec<_>>(),
        )?;
        o.set_item(
            "live_block",
            // With drawn delays: none until the order lands.
            orders
                .iter()
                .map(|x| {
                    (sim.delays().is_none() || x.live_block < u64::MAX).then_some(x.live_block)
                })
                .collect::<Vec<_>>(),
        )?;
        o.set_item(
            "status",
            orders
                .iter()
                .map(|x| status_name(x.status))
                .collect::<Vec<_>>(),
        )?;
        o.set_item(
            "filled",
            orders.iter().map(|x| sz(x.filled)).collect::<Vec<_>>(),
        )?;
        o.set_item(
            "replaces",
            orders
                .iter()
                .map(|x| x.replaces.map(|r| r.0))
                .collect::<Vec<_>>(),
        )?;
        let effect: Vec<_> = (0..orders.len())
            .map(|i| sim.priority_effect(OrderId(i as u32)))
            .collect();
        o.set_item(
            "priority_jumped",
            effect
                .iter()
                .map(|e| e.map(|(j, _)| sz(j)))
                .collect::<Vec<_>>(),
        )?;
        o.set_item(
            "priority_passed",
            effect
                .iter()
                .map(|e| e.map(|(_, p)| sz(p)))
                .collect::<Vec<_>>(),
        )?;
        out.set_item("orders", o)?;
        let ledger = match risk {
            Some(summary) => summary.pnl,
            None => Pnl::try_of_fills(fills, |id| sim.order(id).side, fees, self.scale)
                .map_err(PyValueError::new_err)?,
        };
        let (p, (prio_fees, taker_prio_fees), marked) =
            self.value(sim, ledger).map_err(PyValueError::new_err)?;
        out.set_item("alo_priority_fees", prio_fees)?;
        out.set_item("taker_priority_fees", taker_prio_fees)?;
        if let Some(summary) = risk {
            out.set_item(
                "risk",
                summary.report(py, self.sz_div, marked.map(|m| m.net()))?,
            )?;
        }
        let mark = strategy::mid_price(sim.book(), self.scale);
        let d = PyDict::new(py);
        d.set_item("position", p.position as f64 / self.sz_div)?;
        d.set_item("cash", p.cash)?;
        d.set_item("mark", mark)?;
        d.set_item("inventory", marked.map(|m| m.inventory))?;
        d.set_item("gross", marked.map(|m| m.gross()))?;
        d.set_item("fees", p.fees)?;
        d.set_item("alo_priority_fees", prio_fees)?;
        d.set_item("taker_priority_fees", taker_prio_fees)?;
        d.set_item("net", marked.map(|m| m.net()))?;
        d.set_item("maker_notional", p.maker_notional)?;
        d.set_item("taker_notional", p.taker_notional)?;
        d.set_item("fills", p.fills)?;
        out.set_item("pnl", d)?;
        out.set_item("anomalies", sim.anomalies())?;
        out.set_item("blocks", sim.replay().blocks_done())?;
        Ok(out)
    }
}

/// Iterator over replay chunks.
#[pyclass]
struct ReplayIter {
    events: Arc<Vec<Event>>,
    book: Book,
    pos: usize,
    index: u64,
    depth: usize,
    chunk: usize,
    px_div: f64,
    sz_div: f64,
}

#[allow(clippy::cast_precision_loss)]
#[pymethods]
impl ReplayIter {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__<'py>(&mut self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyDict>>> {
        let events: &[Event] = &self.events;
        let mut cols: Vec<(String, Vec<Option<f64>>)> = Vec::new();
        for side in ["bid", "ask"] {
            for i in 0..self.depth {
                cols.push((format!("{side}_px_{i}"), Vec::new()));
                cols.push((format!("{side}_sz_{i}"), Vec::new()));
            }
        }
        let (mut block, mut ts, mut batches, mut resting) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut n_class: [Vec<usize>; 4] = Default::default();
        while block.len() < self.chunk {
            let Some(b) = next_block(events, self.pos, self.index) else {
                break;
            };
            let mut counts = [0usize; 4];
            for e in &events[b.start..b.end] {
                counts[e.class as usize] += 1;
                self.book
                    .apply(e)
                    .map_err(|err_| err(format!("event {}: {err_}", e.seq)))?;
            }
            block.push(b.index);
            ts.push(b.ts_ns);
            batches.push(b.batches);
            for (col, n) in n_class.iter_mut().zip(counts) {
                col.push(n);
            }
            resting.push(self.book.len());
            let mut c = 0;
            for side in [Side::Bid, Side::Ask] {
                let mut lv = self
                    .book
                    .levels_best_first(side)
                    .filter(|(_, l)| l.total > 0);
                for _ in 0..self.depth {
                    let l = lv.next();
                    cols[c].1.push(l.map(|(px, _)| px.0 as f64 / self.px_div));
                    cols[c + 1]
                        .1
                        .push(l.map(|(_, l)| l.total as f64 / self.sz_div));
                    c += 2;
                }
            }
            self.pos = b.end;
            self.index += 1;
        }
        if block.is_empty() {
            return Ok(None);
        }
        let d = PyDict::new(py);
        d.set_item("block", block)?;
        d.set_item("ts_ns", ts)?;
        d.set_item("batches", batches)?;
        for (name, col) in ["n_lead", "n_maker", "n_cancel", "n_taker"]
            .into_iter()
            .zip(n_class)
        {
            d.set_item(name, col)?;
        }
        d.set_item("resting", resting)?;
        for (k, v) in cols {
            d.set_item(k, v)?;
        }
        Ok(Some(d))
    }
}

/// Check node output for gaps, rewinds and replayable windows; the
/// report as JSON text (`hyperghost.check` parses it).
#[pyfunction]
#[pyo3(signature = (path, checkpoints=None, *, clocks=false))]
fn check_json(path: PathBuf, checkpoints: Option<PathBuf>, clocks: bool) -> PyResult<String> {
    let io_error = |e: std::io::Error| err(format!("{}: {e}", path.display()));
    if clocks {
        let r = hyperghost::check::check_with_clocks(&path, checkpoints.as_deref())
            .map_err(io_error)?;
        serde_json::to_string(&r).map_err(err)
    } else {
        let r = hyperghost::check::check_with(&path, checkpoints.as_deref()).map_err(io_error)?;
        serde_json::to_string(&r).map_err(err)
    }
}

/// Measure order latency in blocks from an order log (CSV text) and node
/// files; the report as JSON, with `sim_latency` added (backlog B8).
#[pyfunction]
#[allow(clippy::too_many_arguments)] // mirrors the Python keyword arguments
#[pyo3(signature = (diffs, coin, log_csv, fills = None, clock_offset_ns = 0, feed_delay_ns = 0, basis = None))]
fn order_latency_json(
    py: Python<'_>,
    diffs: Vec<PathBuf>,
    coin: &str,
    log_csv: &str,
    fills: Option<Vec<PathBuf>>,
    clock_offset_ns: i64,
    feed_delay_ns: u64,
    basis: Option<&str>,
) -> PyResult<String> {
    use hyperghost::order_latency::{Basis, LatencyConfig, measure, read_log, scan};
    let basis = match basis {
        None => None,
        Some("node_write") => Some(Basis::NodeWrite),
        Some("block_time") => Some(Basis::BlockTime),
        Some(b) => {
            return Err(PyValueError::new_err(format!(
                "basis is 'node_write' or 'block_time', not {b:?}"
            )));
        }
    };
    let log = read_log(log_csv.as_bytes()).map_err(PyValueError::new_err)?;
    py.detach(|| {
        let oids: std::collections::HashSet<u64> = log.iter().map(|r| r.oid).collect();
        let fills = match fills.filter(|f| !f.is_empty()) {
            Some(f) => Some(node::open_many(&f).map_err(err)?),
            None => None,
        };
        let scanned =
            scan(node::open_many(&diffs).map_err(err)?, fills, coin, &oids).map_err(err)?;
        let cfg = LatencyConfig {
            basis,
            clock_offset_ns,
            feed_delay_ns,
        };
        let rep = measure(&scanned, &log, cfg);
        let mut v = serde_json::to_value(&rep).map_err(err)?;
        let q = |p| rep.place.quantile(p).map(std::num::NonZeroU64::get);
        v["sim_latency"] = serde_json::json!({"p50": q(0.5), "p90": q(0.9), "p99": q(0.99)});
        serde_json::to_string(&v).map_err(err)
    })
}

/// Use the same send log as the own-orders command.
#[pyfunction]
fn read_sent_csv(text: &str) -> PyResult<Vec<(u64, u64, Option<u64>)>> {
    let rows = hyperghost::own::read_sent(text.as_bytes()).map_err(PyValueError::new_err)?;
    Ok(rows
        .into_iter()
        .map(|(oid, s)| (oid, s.place_ns, s.cancel_ns))
        .collect())
}

/// Native module.
/// The files a node data directory holds for a block range: hourly diffs,
/// fills and statuses, and the checkpoints from the seed (the last one
/// before `from_block`) up to `to_block`.
#[pyfunction]
#[pyo3(signature = (root, checkpoints, from_block = None, to_block = None))]
fn node_dir_files(
    py: Python<'_>,
    root: PathBuf,
    checkpoints: PathBuf,
    from_block: Option<u64>,
    to_block: Option<u64>,
) -> PyResult<Bound<'_, PyDict>> {
    let files = hyperghost::source::NodeDir::new(root, checkpoints)
        .files(hyperghost::source::Window {
            from_block,
            to_block,
        })
        .map_err(err)?;
    let mut cks: Vec<(u64, PathBuf)> = files
        .checkpoints
        .iter()
        .filter_map(|p| hyperghost::source::height_in_name(p).map(|h| (h, p.clone())))
        .collect();
    cks.sort();
    let seed = match from_block {
        Some(f) => cks.iter().rposition(|(h, _)| *h < f),
        None => (!cks.is_empty()).then_some(0),
    }
    .ok_or_else(|| PyValueError::new_err("no checkpoint before the first block asked for"))?;
    let picked: Vec<PathBuf> = cks[seed..]
        .iter()
        .filter(|(h, _)| to_block.is_none_or(|t| *h <= t))
        .map(|(_, p)| p.clone())
        .collect();
    let d = PyDict::new(py);
    d.set_item("diffs", files.diffs)?;
    d.set_item("fills", files.fills)?;
    d.set_item(
        "statuses",
        (!files.statuses.is_empty()).then_some(files.statuses),
    )?;
    let end = to_block.or_else(|| {
        picked
            .last()
            .and_then(|p| hyperghost::source::height_in_name(p))
    });
    d.set_item("checkpoints", picked)?;
    d.set_item("to_block", end)?;
    Ok(d)
}

/// The `(from_block, to_block)` windows between consecutive checkpoints
/// of a node data directory inside a block range.
#[pyfunction]
#[pyo3(signature = (root, checkpoints, from_block = None, to_block = None))]
fn node_dir_segments(
    root: PathBuf,
    checkpoints: PathBuf,
    from_block: Option<u64>,
    to_block: Option<u64>,
) -> PyResult<Vec<(u64, u64)>> {
    let ws = hyperghost::source::NodeDir::new(root, checkpoints)
        .segments(hyperghost::source::Window {
            from_block,
            to_block,
        })
        .map_err(err)?;
    Ok(ws
        .into_iter()
        .filter_map(|w| Some((w.from_block?, w.to_block?)))
        .collect())
}

/// Oids of `coin` in a Hyperliquid API export (`userFills`,
/// `historicalOrders`, ...), given as JSON text (ROADMAP M29).
#[pyfunction]
fn oids_in_export(json: &str, coin: &str) -> PyResult<Vec<u64>> {
    let mut v: Vec<u64> = hyperghost::own::oids_in_export(json, coin)
        .map_err(err)?
        .into_iter()
        .collect();
    v.sort_unstable();
    Ok(v)
}

fn report_dict<'py>(
    py: Python<'py>,
    r: &hftbacktest::ExportReport,
) -> PyResult<Bound<'py, PyDict>> {
    let d = PyDict::new(py);
    d.set_item("records", r.records)?;
    d.set_item("seeded_orders", r.seeded_orders)?;
    d.set_item("events", r.events)?;
    d.set_item("insert_before_adds", r.insert_before_adds)?;
    d.set_item("orders_jumped", r.orders_jumped)?;
    Ok(d)
}

/// Export markets of a node data directory to one hftbacktest `.npy` file
/// each, one checkpoint interval at a time. `markets` is a list of
/// `(coin, sz_decimals)`; `paths` one output path per market. Returns one
/// report per market.
#[pyfunction]
#[pyo3(signature = (data_dir, checkpoints_dir, markets, paths, from_block = None, to_block = None, feed_latency_ns = 0))]
#[allow(clippy::too_many_arguments)] // mirrors the Python keyword arguments
fn export_hftbacktest_node<'py>(
    py: Python<'py>,
    data_dir: PathBuf,
    checkpoints_dir: PathBuf,
    markets: Vec<(String, u32)>,
    paths: Vec<PathBuf>,
    from_block: Option<u64>,
    to_block: Option<u64>,
    feed_latency_ns: i64,
) -> PyResult<Vec<Bound<'py, PyDict>>> {
    if markets.len() != paths.len() {
        return Err(PyValueError::new_err("give one path per market"));
    }
    if markets.iter().any(|(_, d)| *d > 6) {
        return Err(PyValueError::new_err("sz_decimals must be 0 to 6 (perps)"));
    }
    let ms: Vec<Market> = markets.iter().map(|(c, d)| Market::perp(c, *d)).collect();
    let dir = NodeDir::new(data_dir, checkpoints_dir);
    let w = Window {
        from_block,
        to_block,
    };
    let segs = dir.segments(w).map_err(err)?;
    let reports =
        hftbacktest::export_files(&dir, &ms, &segs, &paths, feed_latency_ns).map_err(err)?;
    reports.iter().map(|r| report_dict(py, r)).collect()
}

/// Extract coins and a block range from node files into a new archive
/// directory (`hyperghost extract`); returns the manifest as JSON.
#[pyfunction]
#[allow(clippy::too_many_arguments)] // mirrors the Python keyword arguments
#[allow(clippy::needless_pass_by_value)] // pyo3 hands over owned values
#[pyo3(signature = (inputs, out, coins, from_block = None, to_block = None, checkpoints = None, sz_decimals = None, diffs = None, fills = None, statuses = None, verify = true))]
fn extract_json(
    inputs: Vec<PathBuf>,
    out: PathBuf,
    coins: Vec<String>,
    from_block: Option<u64>,
    to_block: Option<u64>,
    checkpoints: Option<PathBuf>,
    sz_decimals: Option<std::collections::BTreeMap<String, u32>>,
    diffs: Option<Vec<PathBuf>>,
    fills: Option<Vec<PathBuf>>,
    statuses: Option<Vec<PathBuf>>,
    verify: bool,
) -> PyResult<String> {
    use hyperghost::extract::{Archive, Input, Options};
    let mut input = Input::default();
    for (i, p) in inputs.iter().enumerate() {
        let ck = if i == 0 { checkpoints.as_deref() } else { None };
        let f = Input::find(p, ck).map_err(|e| err(format!("{}: {e}", p.display())))?;
        input.diffs.extend(f.diffs);
        input.fills.extend(f.fills);
        input.statuses.extend(f.statuses);
        input.checkpoints.extend(f.checkpoints);
    }
    if inputs.is_empty()
        && let Some(d) = &checkpoints
    {
        input.checkpoints = Input::find(d, Some(d)).map_err(err)?.checkpoints;
    }
    input.diffs.extend(diffs.unwrap_or_default());
    input.fills.extend(fills.unwrap_or_default());
    input.statuses.extend(statuses.unwrap_or_default());
    let mut sz = sz_decimals.unwrap_or_default();
    for c in &coins {
        if !sz.contains_key(c) {
            if let Some(s) = Scale::for_coin(c) {
                sz.insert(c.clone(), s.sz_decimals);
            } else if verify {
                return Err(PyValueError::new_err(format!(
                    "no szDecimals for {c}: pass sz_decimals={{\"{c}\": n}} or verify=False"
                )));
            }
        }
    }
    let opts = Options {
        coins,
        from_block,
        to_block,
        sz_decimals: sz,
    };
    let m = hyperghost::extract::extract(&input, &opts, &out).map_err(err)?;
    let m = if verify {
        let mut a = Archive::open(&out).map_err(err)?;
        let v = a.verify(None).map_err(err)?;
        a.record(v).map_err(err)?;
        a.manifest
    } else {
        m
    };
    serde_json::to_string(&m).map_err(err)
}

/// An archive's files for a block range, shaped like `node_dir_files`,
/// plus its manifest's `szDecimals`.
#[pyfunction]
#[pyo3(signature = (path, from_block = None, to_block = None))]
fn archive_files(
    py: Python<'_>,
    path: PathBuf,
    from_block: Option<u64>,
    to_block: Option<u64>,
) -> PyResult<Bound<'_, PyDict>> {
    let a = hyperghost::extract::Archive::open(&path).map_err(err)?;
    let m = &a.manifest;
    let w = hyperghost::source::Window {
        from_block: from_block.or(Some(m.from_block)),
        to_block: to_block.or(Some(m.to_block)),
    };
    let f = a.files(w);
    let seed = m
        .checkpoints
        .iter()
        .rposition(|c| c.height < w.from_block.unwrap_or(m.from_block))
        .ok_or_else(|| PyValueError::new_err("no checkpoint before the first block asked for"))?;
    let end = w.to_block.unwrap_or(m.to_block);
    let picked: Vec<&hyperghost::extract::CheckpointEntry> = m.checkpoints[seed..]
        .iter()
        .filter(|c| c.height <= end)
        .collect();
    let d = PyDict::new(py);
    d.set_item("diffs", f.diffs)?;
    d.set_item("fills", f.fills)?;
    d.set_item("statuses", (!f.statuses.is_empty()).then_some(f.statuses))?;
    d.set_item(
        "checkpoints",
        picked
            .iter()
            .map(|c| a.dir.join(&c.path))
            .collect::<Vec<_>>(),
    )?;
    d.set_item(
        "heights",
        picked.iter().map(|c| c.height).collect::<Vec<_>>(),
    )?;
    d.set_item("to_block", end)?;
    d.set_item("sz_decimals", m.sz_decimals.clone())?;
    d.set_item("coins", m.coins.clone())?;
    Ok(d)
}

/// Post-only orders and the priority rates they paid, read from a node's
/// `replica_cmds` files.
#[pyclass(frozen)]
struct AloRates {
    inner: Arc<hyperghost::priority::AloRates>,
}

#[pymethods]
impl AloRates {
    /// Rate by oid, in units of 10^-8 of resting notional (0 = unpaid).
    fn rates(&self) -> std::collections::HashMap<u64, u64> {
        self.inner
            .orders
            .iter()
            .map(|(&o, a)| (o, a.rate))
            .collect()
    }

    /// Counts: blocks, orders, paid, not_rested, non_alo_priced, ioc_paid
    /// (IOC orders that paid and filled, whose rates are known), and the
    /// first and last block times read.
    fn info<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let r = &self.inner;
        let d = PyDict::new(py);
        d.set_item("blocks", r.blocks)?;
        d.set_item("orders", r.orders.len())?;
        d.set_item("paid", r.orders.values().filter(|o| o.rate > 0).count())?;
        d.set_item("not_rested", r.not_rested)?;
        d.set_item("non_alo_priced", r.non_alo_priced)?;
        d.set_item("ioc_paid", r.ioc.len())?;
        d.set_item("first_ts_ns", r.first_ts_ns)?;
        d.set_item("last_ts_ns", r.last_ts_ns)?;
        Ok(d)
    }
}

/// Read post-only priority rates for `assets` from `replica_cmds` files,
/// in order (plain, .gz or .zst).
#[pyfunction]
fn read_replica(paths: Vec<PathBuf>, assets: Vec<u32>) -> PyResult<AloRates> {
    let r = node::open_many(&paths).map_err(err)?;
    let inner = hyperghost::priority::read_replica(r, &assets).map_err(err)?;
    Ok(AloRates {
        inner: Arc::new(inner),
    })
}

/// An archive's checkpoint intervals as `(from_block, to_block)`.
#[pyfunction]
fn archive_segments(path: PathBuf) -> PyResult<Vec<(u64, u64)>> {
    let a = hyperghost::extract::Archive::open(&path).map_err(err)?;
    Ok(a.manifest.segments.iter().map(|s| (s.from, s.to)).collect())
}

/// The `flow` option of `simulate` and `Live`.
pub(crate) fn parse_flow(flow: &str) -> PyResult<Flow> {
    match flow {
        "shared" => Ok(Flow::Shared),
        "per_order" => Ok(Flow::PerOrder),
        other => Err(PyValueError::new_err(format!(
            "flow must be shared or per_order, not {other}"
        ))),
    }
}

/// One strategy with its own delay, among several run over the same windows.
struct SegmentRun<'py> {
    strategy: Bound<'py, PyAny>,
    latency: u64,
    delays: Option<Py<NativeDelays>>,
    carry: Option<strategy::RunnerCarry<PyStrategy<'py>>>,
    risk: Option<risk::Risk>,
    heights: Vec<Option<u64>>,
}

/// Run strategies over consecutive verified windows (each a Python replay),
/// carrying the book, each strategy and every hypothetical order from one
/// window to the next, so only one window's events are in memory at a time,
/// and it is loaded once for all of them. `runs` holds `(strategy, latency,
/// delays)`; the strategies do not see each other. Each result equals one
/// `simulate` over all windows' events. Raises, naming the windows, when one
/// does not start where the one before ended, or when its seed differs from
/// the book the runs carried.
#[pyfunction]
#[allow(clippy::too_many_arguments, clippy::needless_pass_by_value)]
fn simulate_segments<'py>(
    py: Python<'py>,
    segments: Bound<'py, PyAny>,
    runs: Vec<(Bound<'py, PyAny>, u64, Option<Py<NativeDelays>>)>,
    cancel_timing: &str,
    maker_fee: f64,
    taker_fee: f64,
    impact: bool,
    alo_rate: u64,
    alo_rates: Option<PyRef<'py, AloRates>>,
    risk: bool,
    taker_rate: u64,
    hype_px: Option<f64>,
    flow: &str,
    seed: u64,
) -> PyResult<Vec<Bound<'py, PyDict>>> {
    let fees = Fees {
        maker: maker_fee,
        taker: taker_fee,
    };
    if runs.is_empty() {
        return Err(PyValueError::new_err("at least one run is required"));
    }
    let mut runs: Vec<SegmentRun<'py>> = runs
        .into_iter()
        .map(|(strategy, latency, delays)| SegmentRun {
            strategy,
            latency,
            delays,
            carry: None,
            risk: risk.then(risk::Risk::default),
            heights: Vec::new(),
        })
        .collect();
    let mut last: Option<(Session, (u64, u64))> = None;
    for (windows, item) in segments.try_iter()?.enumerate() {
        let sess: Bound<'py, Session> = item?.getattr("_session")?.cast_into()?;
        let s = sess.get();
        let bounds = s.node_bounds.or(s.seams).ok_or_else(|| {
            PyValueError::new_err(
                "simulate_segments takes node windows (NodeReplay) or joined hours \
                 (hyperghost.data.july_2026_stretches), not single Oxford windows",
            )
        })?;
        if let Some((prev, end)) = &last {
            if prev.node_bounds.is_some() != s.node_bounds.is_some() {
                return Err(PyValueError::new_err(
                    "node windows and joined hours cannot be one run",
                ));
            }
            // The carried orders and strategy use the first window's units,
            // even when the seam has no book levels to compare.
            if prev.scale != s.scale {
                return Err(PyValueError::new_err(
                    "all windows must use the same price and size decimals",
                ));
            }
            if bounds.0 != end.1 {
                return Err(PyValueError::new_err(if s.node_bounds.is_some() {
                    format!(
                        "window {} starts at checkpoint {} but window {} ended at {}: blocks \
                         {}..={} are missing. Load the missing hours, or run each side of the gap \
                         as its own simulation",
                        windows + 1,
                        bounds.0,
                        windows,
                        end.1,
                        end.1 + 1,
                        bounds.0
                    )
                } else {
                    format!(
                        "window {} does not continue window {windows}: run each stretch of hours \
                         as its own simulation",
                        windows + 1
                    )
                }));
            }
            let before = runs[0].carry.as_ref().expect("a carry follows a window");
            let (a, b) = (before.sim().replay().book().snapshot(), s.seed.snapshot());
            if let Some(d) = a.diff(&b) {
                return Err(PyValueError::new_err(format!(
                    "window {} starts from a book at {} that differs from the one window {} \
                     ended with: {d}",
                    windows + 1,
                    bounds.0,
                    windows
                )));
            }
        }
        for run in &mut runs {
            let mut runner = match run.carry.take() {
                None => Runner::new(
                    s.new_sim(
                        run.latency,
                        cancel_timing,
                        maker_fee,
                        taker_fee,
                        impact,
                        alo_rate,
                        alo_rates.as_deref(),
                        taker_rate,
                        hype_px,
                        flow,
                        run.delays.as_ref().map(|d| (d.get(), seed)),
                    )?,
                    PyStrategy {
                        obj: run.strategy.clone(),
                        px_div: s.px_div,
                        sz_div: s.sz_div,
                        err: None,
                    },
                ),
                Some(mut c) => {
                    if s.paid.is_some() {
                        c.sim_mut()
                            .replace_paid_taker_heights(s.paid_heights.iter().copied());
                    }
                    if taker_rate > 0 {
                        c.sim_mut()
                            .add_ranked_takers(s.ranked_takers(alo_rates.as_deref(), hype_px));
                    }
                    Runner::resume(c, s.events.as_slice())
                }
            };
            while let Some(b) = runner.step() {
                let block = b.map_err(err)?;
                run.heights.resize(runner.sim().fills().len(), block.height);
                if runner.strategy().err.is_some() {
                    break;
                }
                if let Some(summary) = &mut run.risk {
                    summary
                        .observe(s, runner.sim(), fees)
                        .map_err(PyValueError::new_err)?;
                }
            }
            // A failed final callback (or on_start on a quiet window)
            // leaves no events, so suspension alone cannot detect it.
            if let Some(error) = &runner.strategy().err {
                return Err(error.clone_ref(py));
            }
            run.carry = Some(
                runner
                    .suspend()
                    .map_err(|_| PyRuntimeError::new_err("a window ended early"))?,
            );
        }
        // The next window is loaded before this function sees it: let go of
        // this one's events first.
        last = Some((s.without_events(), bounds));
    }
    let Some((sess, _)) = last else {
        return Err(PyValueError::new_err(
            "simulate_segments needs at least one window",
        ));
    };
    runs.into_iter()
        .map(|run| {
            let c = run.carry.expect("every window was run");
            let sim = Simulator::resume(c.into_sim(), &[]);
            sess.sim_result(py, &sim, fees, run.risk.as_ref(), run.heights)
        })
        .collect()
}

/// Run the `hyperghost` command line on `args` (without the program name)
/// and return its exit status. The wheel's `hyperghost` command calls this
/// through `hyperghost.cli.main`. The GIL is released while it runs; a
/// panic is reported on stderr and gives status 101, as the binary's would.
#[pyfunction]
fn _cli(py: Python<'_>, args: Vec<String>) -> i32 {
    py.detach(|| {
        let code = std::panic::catch_unwind(|| hyperghost::cli::run(args));
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let _ = std::io::Write::flush(&mut std::io::stderr());
        match code {
            Ok(code) => (0..=u8::MAX)
                .find(|&n| std::process::ExitCode::from(n) == code)
                .map_or(1, i32::from),
            Err(_) => 101,
        }
    })
}

#[pymodule]
fn _hyperghost(m: &Bound<'_, PyModule>) -> PyResult<()> {
    tools::register(m)?;
    m.add_function(wrap_pyfunction!(risk::lot_bounds, m)?)?;
    m.add_function(wrap_pyfunction!(outside::block_clock, m)?)?;
    m.add_class::<NativeDelays>()?;
    m.add_class::<portfolio::MarketCursor>()?;
    m.add_function(wrap_pyfunction!(_cli, m)?)?;
    m.add_function(wrap_pyfunction!(simulate_segments, m)?)?;
    m.add_class::<OxfordHours>()?;
    m.add_function(wrap_pyfunction!(load_oxford, m)?)?;
    m.add_function(wrap_pyfunction!(load_node, m)?)?;
    m.add_function(wrap_pyfunction!(node_dir_files, m)?)?;
    m.add_function(wrap_pyfunction!(node_dir_segments, m)?)?;
    m.add_function(wrap_pyfunction!(check_json, m)?)?;
    m.add_function(wrap_pyfunction!(order_latency_json, m)?)?;
    m.add_function(wrap_pyfunction!(read_sent_csv, m)?)?;
    m.add_function(wrap_pyfunction!(oids_in_export, m)?)?;
    m.add_function(wrap_pyfunction!(export_hftbacktest_node, m)?)?;
    m.add_function(wrap_pyfunction!(extract_json, m)?)?;
    m.add_function(wrap_pyfunction!(archive_files, m)?)?;
    m.add_function(wrap_pyfunction!(archive_segments, m)?)?;
    m.add_function(wrap_pyfunction!(read_replica, m)?)?;
    m.add_class::<AloRates>()?;
    m.add_class::<Session>()?;
    m.add_class::<ReplayIter>()?;
    m.add_class::<Context>()?;
    m.add_class::<multi::Markets>()?;
    m.add_class::<live::NativeLive>()?;
    m.add_class::<live::NativeDemo>()?;
    Ok(())
}
