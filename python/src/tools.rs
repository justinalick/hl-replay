//! Execution reports shared with the CLI.
use hl_replay::execution_cost::{self, Request};
use pyo3::{exceptions::PyValueError, prelude::*};

pub(super) fn parse(s: &str) -> PyResult<Request> {
    serde_json::from_str(s).map_err(|_| PyValueError::new_err("invalid cost request"))
}
#[pyfunction]
pub(super) fn cost_json(input: Option<&str>, options: &str) -> PyResult<String> {
    let mut v = execution_cost::snapshot(input.unwrap_or(execution_cost::DEMO), &parse(options)?)
        .map_err(PyValueError::new_err)?;
    v["synthetic"] = input.is_none().into();
    Ok(v.to_string())
}
#[pyfunction]
pub(super) fn review_json(input: &str, intents: Option<&str>) -> PyResult<String> {
    Ok(hl_replay::review::review(input, intents)
        .map_err(PyValueError::new_err)?
        .to_string())
}
