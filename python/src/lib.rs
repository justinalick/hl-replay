//! Python bindings for hl-replay: load and reconcile Oxford L4 data, then
//! read events and per-batch book state as columns for Polars.

use std::path::PathBuf;
use std::sync::Arc;

use hl_replay::oxford::{self, Joined, diff::parse_diffs};
use hl_replay::reconcile::replay_oxford;
use hl_replay::replay::next_batch;
use hl_replay::{Book, Class, EventKind, RemoveReason, Scale, Side};
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;

fn err(e: impl std::fmt::Display) -> PyErr {
    PyRuntimeError::new_err(e.to_string())
}

fn divisor(decimals: u32) -> f64 {
    10f64.powi(i32::try_from(decimals).unwrap_or(0))
}

/// Reconciled Oxford data for one coin.
#[pyclass(frozen)]
struct Session {
    joined: Arc<Joined>,
    px_div: f64,
    sz_div: f64,
    report: Vec<(&'static str, usize)>,
}

/// Load an Oxford L4 window and reconcile it. Raises on any inconsistency.
#[pyfunction]
fn load_oxford(
    diffs: PathBuf,
    statuses: PathBuf,
    trades: PathBuf,
    coin: &str,
) -> PyResult<Session> {
    let scale = Scale::for_coin(coin)
        .ok_or_else(|| PyValueError::new_err(format!("unknown coin {coin}")))?;
    let statuses =
        oxford::parse_statuses(&oxford::read_gz(&statuses).map_err(err)?).map_err(err)?;
    let diffs = parse_diffs(&oxford::read_gz(&diffs).map_err(err)?, coin, scale).map_err(err)?;
    let trades =
        oxford::parse_trades(&oxford::read_gz(&trades).map_err(err)?, coin, scale).map_err(err)?;
    let joined = oxford::join(&diffs, &statuses, &trades, scale);
    let (_, r) = replay_oxford(&joined, &statuses, scale).map_err(err)?;
    Ok(Session {
        joined: Arc::new(joined),
        px_div: divisor(scale.px_decimals),
        sz_div: divisor(scale.sz_decimals),
        report: vec![
            ("events", r.events),
            ("ts_groups", r.ts_groups),
            ("seeds", r.seeds),
            ("fills", r.fills),
            ("resizes", r.resizes),
            ("removes_fill", r.removes.0),
            ("removes_cancel", r.removes.1),
            ("resting_at_end", r.resting_at_end),
        ],
    })
}

#[allow(clippy::cast_precision_loss)]
#[pymethods]
impl Session {
    /// Reconciliation counts.
    fn report<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let d = PyDict::new(py);
        for (k, v) in &self.report {
            d.set_item(k, v)?;
        }
        Ok(d)
    }

    /// Every joined event as columns.
    fn events<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let ev = &self.joined.events;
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
        let sz = |s: hl_replay::Sz| s.0 as f64 / self.sz_div;
        for e in ev {
            ts.push(e.ts_ns);
            seq.push(e.seq);
            oid.push(e.oid);
            side.push(match e.side {
                Side::Bid => "bid",
                Side::Ask => "ask",
            });
            px.push(e.px.0 as f64 / self.px_div);
            let (k, b, a, r) = match e.kind {
                EventKind::Add { sz: s, .. } => ("add", None, Some(sz(s)), None),
                EventKind::Fill { before, after } => {
                    ("fill", Some(sz(before)), Some(sz(after)), None)
                }
                EventKind::Resize { before, after } => {
                    ("resize", Some(sz(before)), Some(sz(after)), None)
                }
                EventKind::Remove { reason } => (
                    "remove",
                    None,
                    None,
                    Some(match reason {
                        RemoveReason::Fill => "fill",
                        RemoveReason::Cancel(_) => "cancel",
                        RemoveReason::Unknown => "unknown",
                    }),
                ),
            };
            kind.push(k);
            before.push(b);
            after.push(a);
            reason.push(r);
            class.push(match e.class {
                Class::Maker => "maker",
                Class::Cancel => "cancel",
                Class::Taker => "taker",
            });
        }
        let d = PyDict::new(py);
        d.set_item("ts_ns", ts)?;
        d.set_item("seq", seq)?;
        d.set_item("oid", oid)?;
        d.set_item("side", side)?;
        d.set_item("px", px)?;
        d.set_item("kind", kind)?;
        d.set_item("size_before", before)?;
        d.set_item("size_after", after)?;
        d.set_item("remove_reason", reason)?;
        d.set_item("class", class)?;
        Ok(d)
    }

    /// Iterate the batch replay; each item is up to `chunk` batches of
    /// per-batch rows with the top `depth` levels after the batch.
    #[pyo3(signature = (depth = 1, chunk = 10_000))]
    fn replay(&self, depth: usize, chunk: usize) -> PyResult<ReplayIter> {
        if chunk == 0 {
            return Err(PyValueError::new_err("chunk must be positive"));
        }
        Ok(ReplayIter {
            book: self.joined.seeded_book().map_err(err)?,
            joined: Arc::clone(&self.joined),
            pos: 0,
            index: 0,
            depth,
            chunk,
            px_div: self.px_div,
            sz_div: self.sz_div,
        })
    }
}

/// Iterator over replay chunks.
#[pyclass]
struct ReplayIter {
    joined: Arc<Joined>,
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
        let events = &self.joined.events;
        let mut cols: Vec<(String, Vec<Option<f64>>)> = Vec::new();
        for side in ["bid", "ask"] {
            for i in 0..self.depth {
                cols.push((format!("{side}_px_{i}"), Vec::new()));
                cols.push((format!("{side}_sz_{i}"), Vec::new()));
            }
        }
        let (mut batch, mut ts, mut n_maker, mut n_cancel, mut n_taker, mut resting) = (
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );
        while batch.len() < self.chunk {
            let Some(b) = next_batch(events, self.pos, self.index) else {
                break;
            };
            for e in &events[b.start..b.end] {
                self.book
                    .apply(e)
                    .map_err(|e| err(format!("event {}: {e}", b.start)))?;
            }
            batch.push(b.index);
            ts.push(b.ts_ns);
            n_maker.push(b.maker_end - b.start);
            n_cancel.push(b.cancel_end - b.maker_end);
            n_taker.push(b.end - b.cancel_end);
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
        if batch.is_empty() {
            return Ok(None);
        }
        let d = PyDict::new(py);
        d.set_item("batch", batch)?;
        d.set_item("ts_ns", ts)?;
        d.set_item("n_maker", n_maker)?;
        d.set_item("n_cancel", n_cancel)?;
        d.set_item("n_taker", n_taker)?;
        d.set_item("resting", resting)?;
        for (k, v) in cols {
            d.set_item(k, v)?;
        }
        Ok(Some(d))
    }
}

/// Native module.
#[pymodule]
fn _hl_replay(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(load_oxford, m)?)?;
    m.add_class::<Session>()?;
    m.add_class::<ReplayIter>()?;
    Ok(())
}
