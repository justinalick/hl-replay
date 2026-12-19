//! Execution reports shared with the CLI.
use hl_replay::{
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
fn review_json(input: &str, intents: Option<&str>) -> PyResult<String> {
    Ok(review::review(input, intents)
        .map_err(PyValueError::new_err)?
        .to_string())
}
#[pyfunction]
fn benchmark_data(kind: &str, path: Option<PathBuf>) -> PyResult<String> {
    match (kind, path) {
        ("html", None) => Ok(benchmark::HTML.into()),
        ("csv", None) => Ok(benchmark::HOURS.into()),
        ("inputs", None) => Ok(benchmark::INPUTS.into()),
        ("verify", Some(dir)) => Ok(benchmark::verify(&dir)
            .map_err(PyValueError::new_err)?
            .to_string()),
        _ => Err(PyValueError::new_err(
            "choose html, csv, inputs or verify with directory",
        )),
    }
}
pub(super) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(cost_json, m)?)?;
    m.add_function(wrap_pyfunction!(review_json, m)?)?;
    m.add_function(wrap_pyfunction!(benchmark_data, m)?)
}
