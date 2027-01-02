//! `hyperghost.Live`: a verified L4 book from a running node (M31).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use hyperghost::live::{Health, Live as RsLive, LiveConfig, PriorityFeed, VirtualState};
use hyperghost::sim::Tif;
use hyperghost::{Px, Scale, Side, Sz};
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;

fn err(e: impl std::fmt::Display) -> PyErr {
    PyRuntimeError::new_err(e.to_string())
}

fn duration(name: &str, value: f64, floor: f64) -> PyResult<Duration> {
    let invalid = || PyValueError::new_err(format!("{name} must be finite and representable"));
    if !value.is_finite() {
        return Err(invalid());
    }
    Duration::try_from_secs_f64(value.max(floor)).map_err(|_| invalid())
}

fn pow10(d: u32) -> f64 {
    10f64.powi(i32::try_from(d).unwrap_or(0))
}

/// (side, px, sz, orders).
type L2Row = (&'static str, f64, f64, u32);
/// (side, px, oid, sz).
type L4Row = (&'static str, f64, u64, f64);

/// Native fake node; use it through `hyperghost.LiveDemo`.
#[pyclass]
pub(crate) struct NativeDemo {
    inner: Option<hyperghost::live::demo::Demo>,
}

impl NativeDemo {
    fn get(&self) -> PyResult<&hyperghost::live::demo::Demo> {
        self.inner
            .as_ref()
            .ok_or_else(|| PyRuntimeError::new_err("the demo is closed"))
    }
}

#[pymethods]
impl NativeDemo {
    #[new]
    fn new(fixture: PathBuf, speed: f64) -> PyResult<Self> {
        Ok(Self {
            inner: Some(hyperghost::live::demo::Demo::start(&fixture, speed).map_err(err)?),
        })
    }

    /// The node data directory being written.
    fn root(&self) -> PyResult<PathBuf> {
        Ok(self.get()?.root().to_owned())
    }

    /// The checkpoint directory.
    fn checkpoints(&self) -> PyResult<PathBuf> {
        Ok(self.get()?.checkpoints())
    }

    /// First and last block of the recording.
    fn blocks(&self) -> PyResult<(u64, u64)> {
        Ok(self.get()?.blocks())
    }

    /// Last block written so far.
    fn written(&self) -> PyResult<u64> {
        Ok(self.get()?.written())
    }

    /// True once every block is written.
    fn finished(&self) -> PyResult<bool> {
        Ok(self.get()?.finished())
    }

    /// Stop writing and remove the directory.
    fn close(&mut self) -> PyResult<()> {
        if let Some(mut d) = self.inner.take() {
            d.stop().map_err(err)?;
        }
        Ok(())
    }
}

/// Native live view; use it through `hyperghost.Live`.
#[pyclass(unsendable)]
pub(crate) struct NativeLive {
    inner: RsLive,
    python_delivery: hyperghost::live::Histogram,
}

impl NativeLive {
    fn scale(&self, coin: &str) -> PyResult<Scale> {
        let k = self
            .inner
            .market(coin)
            .ok_or_else(|| PyValueError::new_err(format!("{coin} is not a market of this view")))?;
        Ok(self.inner.markets()[k].1)
    }
}

#[pymethods]
impl NativeLive {
    #[new]
    #[pyo3(signature = (root, checkpoints, markets, statuses=None, info_server=None,
                        snapshot_every_s=600.0, max_unverified=30_000, stall_s=5.0, watch=true, keep_snapshots=false,
                        replica_cmds=None, asset_ids=vec![], hype_px=None, flow="shared"))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        root: PathBuf,
        checkpoints: PathBuf,
        markets: Vec<(String, u32)>,
        statuses: Option<bool>,
        info_server: Option<String>,
        snapshot_every_s: f64,
        max_unverified: u64,
        stall_s: f64,
        watch: bool,
        keep_snapshots: bool,
        replica_cmds: Option<PathBuf>,
        asset_ids: Vec<u32>,
        hype_px: Option<f64>,
        flow: &str,
    ) -> PyResult<Self> {
        if let Some((coin, _)) = markets.iter().find(|(_, d)| *d > 6) {
            return Err(PyValueError::new_err(format!(
                "{coin} sz_decimals must be 0 to 6"
            )));
        }
        let ms: Vec<(&str, Scale)> = markets
            .iter()
            .map(|(c, d)| (c.as_str(), Scale::perp(*d)))
            .collect();
        let mut cfg = LiveConfig::new(root, checkpoints, &ms);
        cfg.statuses = statuses;
        cfg.info_server = info_server;
        cfg.snapshot_every = duration("snapshot_every_s", snapshot_every_s, 1.0)?;
        // Snapshot pruning retains three intervals.
        if cfg.snapshot_every.checked_mul(3).is_none() {
            return Err(PyValueError::new_err("snapshot_every_s is too large"));
        }
        cfg.max_unverified = max_unverified;
        cfg.stall = duration("stall_s", stall_s, 0.0)?;
        cfg.watch = watch;
        cfg.prune_snapshots = !keep_snapshots;
        cfg.priority = replica_cmds.map(|dir| PriorityFeed::new(dir, &asset_ids));
        cfg.hype_px = hype_px;
        cfg.flow = crate::parse_flow(flow)?;
        Ok(Self {
            inner: RsLive::open(cfg).map_err(err)?,
            python_delivery: hyperghost::live::Histogram::default(),
        })
    }

    /// Read what the node wrote since the last call: (blocks, notes).
    fn poll(&mut self) -> PyResult<(u64, Vec<String>)> {
        let p = self.inner.poll().map_err(err)?;
        Ok((p.blocks, p.notes.iter().map(ToString::to_string).collect()))
    }

    /// Ages at a shared monotonic instant for the fixture trace recorder.
    fn last_apply_ages(&self) -> Option<(u64, u128, u128)> {
        let (height, received, applied) = self.inner.last_apply_span()?;
        let now = std::time::Instant::now();
        Some((
            height,
            (now - received).as_nanos(),
            (now - applied).as_nanos(),
        ))
    }

    /// Deliver a single block, including its own depth, even during catch-up.
    #[allow(clippy::cast_precision_loss)]
    #[pyo3(signature = (depth, include_l4 = true))]
    fn poll_block<'py>(
        &mut self,
        py: Python<'py>,
        depth: usize,
        include_l4: bool,
    ) -> PyResult<Bound<'py, PyDict>> {
        if depth == 0 {
            return Err(PyValueError::new_err("depth must be positive"));
        }
        let start = Instant::now();
        let (p, block) = self.inner.poll_block().map_err(err)?;
        let out = PyDict::new(py);
        out.set_item("blocks", p.blocks)?;
        out.set_item(
            "notes",
            p.notes.iter().map(ToString::to_string).collect::<Vec<_>>(),
        )?;
        out.set_item(
            "reset",
            p.notes.iter().any(|n| {
                matches!(
                    n,
                    hyperghost::live::Note::Seeded { .. } | hyperghost::live::Note::Stopped { .. }
                )
            }),
        )?;
        let lag = block.as_ref().map(|b| b.height.saturating_sub(b.verified));
        if let Some(block) = block {
            out.set_item("block", block.height)?;
            out.set_item("block_time_ns", block.ts_ns)?;
            let markets = PyDict::new(py);
            for m in block.markets {
                let pd = pow10(m.scale.px_decimals);
                let sd = pow10(m.scale.sz_decimals);
                let d = PyDict::new(py);
                let mut levels: Vec<L2Row> = Vec::new();
                let mut queue: Vec<L4Row> = Vec::new();
                for l in hyperghost::snapshot::l2(m.book, depth) {
                    let side = if l.side == Side::Bid { "bid" } else { "ask" };
                    let px = l.px.0 as f64 / pd;
                    levels.push((side, px, l.sz.0 as f64 / sd, l.orders));
                    if include_l4 {
                        for (oid, sz) in m.book.level_orders(l.side, l.px) {
                            queue.push((side, px, oid, sz.0 as f64 / sd));
                        }
                    }
                }
                d.set_item("l2", levels)?;
                if include_l4 {
                    d.set_item("l4", queue)?;
                }
                let mut executions = Vec::new();
                for (e, sz) in m.executions() {
                    let fill = PyDict::new(py);
                    fill.set_item("seq", e.seq)?;
                    fill.set_item("maker_oid", e.oid)?;
                    fill.set_item("side", if e.side == Side::Ask { "B" } else { "A" })?;
                    fill.set_item("px", e.px.0 as f64 / pd)?;
                    fill.set_item("sz", sz.0 as f64 / sd)?;
                    executions.push(fill);
                }
                d.set_item("executions", executions)?;
                markets.set_item(m.coin, d)?;
            }
            out.set_item("markets", markets)?;
        } else {
            out.set_item("block", py.None())?;
        }
        let health = self.health(py)?;
        if let Some(lag) = lag {
            health.set_item("blocks_since_verified", lag)?;
        }
        out.set_item("health", health)?;
        out.set_item("integrity", self.integrity(py)?)?;
        if lag.is_some() {
            self.python_delivery
                .add(u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX));
        }
        Ok(out)
    }

    /// Wait up to `timeout_s` for the node to write (see `Live::wait`);
    /// true if woken by a change. Releases the GIL while waiting.
    fn wait(&mut self, py: Python<'_>, timeout_s: f64) -> PyResult<bool> {
        let t = duration("timeout_s", timeout_s, 0.0)?;
        let w = self.inner.waiter();
        Ok(py.detach(|| w.wait(t)))
    }

    /// True when watching the node's directories for changes.
    fn watching(&self) -> bool {
        self.inner.watching()
    }

    /// Why the watch could not be set up, if it could not.
    fn watch_error(&self) -> Option<String> {
        self.inner.watch_error().map(str::to_owned)
    }

    fn integrity<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let result = PyDict::new(py);
        for (name, c) in self.inner.stream_counts() {
            let counts = PyDict::new(py);
            counts.set_item("received", c.received)?;
            counts.set_item("expected", c.received + c.missing)?;
            counts.set_item("missing", c.missing)?;
            counts.set_item("duplicates", c.duplicates)?;
            result.set_item(name, counts)?;
        }
        Ok(result)
    }

    /// Health as a dict.
    fn health<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let d = PyDict::new(py);
        match self.inner.health() {
            Health::Serving { verified } => {
                d.set_item("serving", true)?;
                d.set_item("verified_at", *verified)?;
                d.set_item("blocks_since_verified", self.inner.blocks_since_verified())?;
            }
            Health::Resyncing { reason, need } => {
                d.set_item("serving", false)?;
                d.set_item("reason", reason)?;
                d.set_item("need", *need)?;
            }
        }
        d.set_item("statuses", self.inner.has_statuses())?;
        Ok(d)
    }

    /// (block, block time ns) of the last block read, or None.
    fn head(&self) -> Option<(u64, u64)> {
        self.inner.head()
    }

    /// Top `depth` levels per side: (side, px, sz, orders), bids then asks,
    /// best first; None when not serving.
    fn l2(&self, coin: &str, depth: usize) -> PyResult<Option<Vec<L2Row>>> {
        let s = self.scale(coin)?;
        let (pd, sd) = (pow10(s.px_decimals), pow10(s.sz_decimals));
        #[allow(clippy::cast_precision_loss)]
        Ok(self.inner.book(coin).map(|b| {
            hyperghost::snapshot::l2(b, depth)
                .into_iter()
                .map(|l| {
                    (
                        if l.side == Side::Bid { "bid" } else { "ask" },
                        l.px.0 as f64 / pd,
                        l.sz.0 as f64 / sd,
                        l.orders,
                    )
                })
                .collect()
        }))
    }

    /// Every resting order, as (side, px, oid, sz) in queue order; None
    /// when not serving.
    fn l4(&self, coin: &str) -> PyResult<Option<Vec<L4Row>>> {
        let s = self.scale(coin)?;
        let (pd, sd) = (pow10(s.px_decimals), pow10(s.sz_decimals));
        let Some(b) = self.inner.book(coin) else {
            return Ok(None);
        };
        let mut out = Vec::with_capacity(b.len());
        for side in [Side::Bid, Side::Ask] {
            let name = if side == Side::Bid { "bid" } else { "ask" };
            for (px, _) in b.levels_best_first(side) {
                for (oid, sz) in b.level_orders(side, px) {
                    #[allow(clippy::cast_precision_loss)]
                    out.push((name, px.0 as f64 / pd, oid, sz.0 as f64 / sd));
                }
            }
        }
        Ok(Some(out))
    }

    /// Size ahead of a resting order in its queue, or None.
    fn queue_ahead(&self, coin: &str, oid: u64) -> PyResult<Option<f64>> {
        let s = self.scale(coin)?;
        #[allow(clippy::cast_precision_loss)]
        Ok(self
            .inner
            .queue_ahead(coin, oid)
            .map(|a| a.0 as f64 / pow10(s.sz_decimals)))
    }

    /// Follow a client order id (needs order statuses).
    fn watch_cloid(&mut self, cloid: &str) {
        self.inner.watch_cloid(cloid);
    }

    /// The oid of a followed cloid, once seen open.
    fn cloid_oid(&self, cloid: &str) -> Option<u64> {
        self.inner.cloid_oid(cloid)
    }

    /// Place a hypothetical order (tif "alo", "gtc" or "ioc"); returns its id.
    #[pyo3(signature = (coin, side, px, sz, latency=1, tif="alo", rate=0))]
    #[allow(clippy::too_many_arguments)] // the Python arguments
    fn place(
        &mut self,
        coin: &str,
        side: &str,
        #[pyo3(from_py_with = crate::action_amount)] px: f64,
        #[pyo3(from_py_with = crate::action_amount)] sz: f64,
        latency: u64,
        tif: &str,
        rate: u64,
    ) -> PyResult<usize> {
        let s = self.scale(coin)?;
        let side = match side {
            "bid" | "buy" | "B" => Side::Bid,
            "ask" | "sell" | "A" => Side::Ask,
            o => return Err(PyValueError::new_err(format!("side {o:?}: bid or ask"))),
        };
        let tif = match tif {
            "alo" => Tif::Alo,
            "gtc" => Tif::Gtc,
            "ioc" => Tif::Ioc,
            o => return Err(PyValueError::new_err(format!("tif {o:?}: alo, gtc or ioc"))),
        };
        // Exact units, as `simulate` reads them: off-grid, zero or negative
        // input raises instead of being rounded.
        let p = crate::units(px, pow10(s.px_decimals), "price")?;
        let z = crate::units(sz, pow10(s.sz_decimals), "size")?;
        let p = Px(i64::try_from(p)
            .map_err(|_| PyValueError::new_err(format!("price {px} is too large")))?);
        self.inner
            .place_order_paying(coin, side, p, Sz(z), tif, latency, rate)
            .map_err(|e| PyValueError::new_err(e.to_string()))
    }

    /// The price of HYPE, to rank takers by the fees they paid.
    fn set_hype_px(&mut self, px: Option<f64>) {
        self.inner.set_hype_px(px);
    }

    /// Why the priority rates can no longer be read, if they can't.
    fn priority_error(&self) -> Option<&str> {
        self.inner.priority_error()
    }

    /// A hypothetical order as a dict: state, ahead, remaining, fills,
    /// taker_fills.
    #[pyo3(signature = (id, maker_start=0, taker_start=0))]
    fn virtual_order<'py>(
        &self,
        py: Python<'py>,
        id: usize,
        maker_start: usize,
        taker_start: usize,
    ) -> PyResult<Bound<'py, PyDict>> {
        let v = self
            .inner
            .virtual_order(id)
            .ok_or_else(|| PyValueError::new_err(format!("no order {id}")))?;
        let s = self.inner.markets()[v.market].1;
        let sd = pow10(s.sz_decimals);
        let pd = pow10(s.px_decimals);
        let d = PyDict::new(py);
        let (state, why) = match &v.state {
            VirtualState::Pending { .. } => ("pending", None),
            VirtualState::Resting => ("resting", None),
            VirtualState::Filled => ("filled", None),
            VirtualState::Expired => ("expired", None),
            VirtualState::Dropped(w) => ("dropped", Some(w.clone())),
        };
        d.set_item("state", state)?;
        d.set_item("reason", why)?;
        d.set_item("rates_missing", v.rates_missing)?;
        #[allow(clippy::cast_precision_loss)]
        {
            d.set_item("ahead", v.ahead().map(|a| a.0 as f64 / sd))?;
            d.set_item("remaining", v.remaining().0 as f64 / sd)?;
            let fills: Vec<(u64, f64)> = v
                .fills
                .get(maker_start..)
                .ok_or_else(|| PyValueError::new_err("invalid maker offset"))?
                .iter()
                .map(|(b, z)| (*b, z.0 as f64 / sd))
                .collect();
            d.set_item("fills", fills)?;
            let taker: Vec<(u64, f64, f64)> = v
                .taker_fills
                .get(taker_start..)
                .ok_or_else(|| PyValueError::new_err("invalid taker offset"))?
                .iter()
                .map(|(b, p, z)| (*b, p.0 as f64 / pd, z.0 as f64 / sd))
                .collect();
            d.set_item("taker_fills", taker)?;
            let denom = pd * sd * hyperghost::priority::RATE_DENOM as f64;
            d.set_item("priority_fee", v.priority_fee as f64 / denom)?;
            d.set_item("priority_jumped", v.jumped().0 as f64 / sd)?;
            d.set_item("priority_passed", v.passed().0 as f64 / sd)?;
        }
        Ok(d)
    }

    /// Timings: blocks, events, latency and per-block cost quantiles (ns).
    fn stats<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        use hyperghost::live::Stats;
        let s = self.inner.stats();
        let d = PyDict::new(py);
        d.set_item("blocks", s.blocks)?;
        d.set_item("integrity", self.integrity(py)?)?;
        d.set_item("events", s.events)?;
        d.set_item("latency_samples", s.latency_ns.len())?;
        for (name, v) in [("latency_ns", &s.latency_ns), ("cost_ns", &s.cost_ns)] {
            d.set_item(format!("{name}_p50"), Stats::quantile(v, 0.5))?;
            d.set_item(format!("{name}_p99"), Stats::quantile(v, 0.99))?;
        }
        for (name, h) in [
            ("poll", &s.poll_hist),
            ("delivery", &s.delivery_hist),
            ("write_to_delivery", &s.write_to_delivery_hist),
            ("python_delivery", &self.python_delivery),
        ] {
            d.set_item(format!("{name}_count"), h.count())?;
            d.set_item(format!("{name}_ns_max"), h.max_ns())?;
            d.set_item(format!("{name}_ns_sum"), h.sum_ns())?;
        }
        d.set_item("read_ns_per_block", s.read_ns.checked_div(s.blocks))?;
        Ok(d)
    }
}
