//! Execution reports shared with the CLI.
use hyperghost::{
    benchmark,
    execution_cost::{self, Request},
    review,
};
use pyo3::{exceptions::PyValueError, prelude::*};
use std::path::PathBuf;

pub(super) fn parse(s: &str) -> PyResult<Request> {
    serde_json::from_str(s).map_err(|_| PyValueError::new_err("invalid cost request"))
}
#[pyfunction]
fn cost_json(input: Option<&str>, options: &str) -> PyResult<String> {
    let mut v = execution_cost::snapshot(input.unwrap_or(execution_cost::DEMO), &parse(options)?)
        .map_err(PyValueError::new_err)?;
    v["synthetic"] = input.is_none().into();
    Ok(v.to_string())
}
#[pyfunction]
#[pyo3(signature = (input, intents, marks=false))]
fn review_json(input: &str, intents: Option<&str>, marks: bool) -> PyResult<String> {
    let result = if marks {
        review::review_with_marks(input, intents)
    } else {
        review::review(input, intents)
    };
    Ok(result.map_err(PyValueError::new_err)?.to_string())
}
#[pyfunction]
fn benchmark_data(kind: &str, path: Option<PathBuf>) -> PyResult<String> {
    match (kind, path) {
        ("html", None) => Ok(benchmark::HTML.into()),
        ("csv", None) => Ok(benchmark::HOURS.into()),
        ("inputs", None) => Ok(benchmark::INPUTS.into()),
        ("uncertainty", None) => Ok(benchmark::uncertainty()
            .map_err(PyValueError::new_err)?
            .to_string()),
        ("verify", Some(dir)) => Ok(benchmark::verify(&dir)
            .map_err(PyValueError::new_err)?
            .to_string()),
        _ => Err(PyValueError::new_err(
            "choose html, csv, inputs, uncertainty or verify with directory",
        )),
    }
}
pub(super) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(cost_json, m)?)?;
    m.add_function(wrap_pyfunction!(review_json, m)?)?;
    m.add_function(wrap_pyfunction!(benchmark_data, m)?)
}

pub(super) fn trace(
    s: &super::Session,
    seed: u64,
    count: usize,
    unknown: bool,
) -> PyResult<String> {
    use hyperghost::{
        EventKind, RemoveReason, Side,
        fidelity::{self, HoldoutOpts},
    };
    use serde_json::json;
    let pool = fidelity::candidates_with(&s.events, unknown);
    let ids = fidelity::sample(&pool.eligible, seed, count.min(pool.eligible.len()));
    let mut predicted = Vec::new();
    let opts = HoldoutOpts {
        paid_takers: None,
        replay: s.cfg,
        assume_window_adds_paid: false,
        first_in_block: false,
        alo_rates: None,
        twin_rate: None,
    };
    let hs = fidelity::holdout_observed_with_heights(
        &s.seed,
        &s.events,
        &ids,
        &opts,
        s.paid.as_ref().map(|_| s.paid_heights.as_slice()),
        |oid, f| {
            predicted.push((oid, f.ts_ns, f.px.0, f.sz.0, f.block));
        },
    )
    .map_err(|e| PyValueError::new_err(e.to_string()))?;
    let orders:Vec<_>=hs.iter().map(|h|json!({"oid":h.oid,"actual":h.filled.0,"predicted":h.twin_filled.0,"exact":h.exact_filled.0,
        "sign":if h.side==Side::Bid{1}else{-1},"ahead":h.ahead_at_add.0,"excluded":h.excluded,"tif":format!("{:?}",h.tif),"fate":format!("{:?}",h.fate),"status":format!("{:?}",h.twin_status)})).collect();
    let mut book = s.seed.clone();
    let selected: std::collections::HashSet<_> = ids.iter().copied().collect();
    let mut actual = Vec::new();
    let mut marks = Vec::new();
    for (i, e) in s.events.iter().enumerate() {
        if selected.contains(&e.oid) {
            let qty = match e.kind {
                EventKind::Fill { before, after } => before.0 - after.0,
                EventKind::Remove {
                    reason: RemoveReason::Fill,
                } => book.size_of(e.oid).map_or(0, |q| q.0),
                _ => 0,
            };
            if qty > 0 {
                actual.push((e.oid, e.ts_ns, e.px.0, qty, e.seq));
            }
        }
        book.apply(e)
            .map_err(|_| PyValueError::new_err("cannot reconstruct print"))?;
        if s.events.get(i + 1).is_none_or(|n| n.ts_ns != e.ts_ns) {
            let mid = book
                .best_bid()
                .zip(book.best_ask())
                .and_then(|(b, a)| (b < a).then(|| i128::from(b.0) + i128::from(a.0)));
            marks.push((e.ts_ns, mid));
        }
    }
    Ok(json!({"eligible":pool.eligible.len(),"same_block":pool.within_one_block.len(),"orders":orders,"actual":actual,"predicted":predicted,"marks":marks,"divisor":s.px_div*s.sz_div}).to_string())
}
