//! Price a batch of node heights with a single forward replay.

use super::{Session, cost_value, tools};
use hyperghost::{
    replay::Replay,
    snapshot::{At, advance_through_unverified},
};
use pyo3::{PyResult, exceptions::PyValueError};
use serde_json::json;

pub(super) fn series(session: &Session, options: &str, blocks: Vec<u64>) -> PyResult<String> {
    let (seed, verified_to) = session
        .node_bounds
        .ok_or_else(|| PyValueError::new_err("cost_series requires node data"))?;
    let request = tools::parse(options)?;
    request
        .validate(session.scale)
        .map_err(PyValueError::new_err)?;
    if blocks.is_empty() {
        return Ok("[]".into());
    }
    for &height in &blocks {
        if !(seed..=verified_to).contains(&height) {
            return Err(PyValueError::new_err(format!(
                "block {height} outside verified range {seed}..={verified_to}"
            )));
        }
    }

    let mut ordered: Vec<_> = blocks.into_iter().enumerate().collect();
    ordered.sort_by_key(|&(_, height)| height);
    let mut replay = Replay::new(session.seed.clone(), &session.events, session.cfg);
    let mut reports = Vec::new();
    let mut indices = vec![0; ordered.len()];
    let mut groups = ordered.chunk_by(|a, b| a.1 == b.1).peekable();
    while let Some(mut group) = groups.next() {
        let target = group[0].1;
        let stamp = advance_through_unverified(&mut replay, At::Block(target))
            .map_err(|e| super::err(format!("block {target}: {e}")))?;
        let mut value = cost_value(replay.book(), session.scale, &request, stamp)
            .map_err(|e| PyValueError::new_err(format!("block {target}: {e}")))?;
        value["seed_height"] = json!(seed);
        value["verified_to"] = json!(verified_to);
        value["seeded"] = json!(stamp.is_none());

        // The book and its stamp stay fixed until the next coin event.
        // Finish every request in that gap before advancing the book.
        let next = replay.events().get(replay.position()).and_then(|e| e.block);
        loop {
            let height = group[0].1;
            value["requested_block"] = json!(height);
            value["event_age_blocks"] = json!(stamp.and_then(|s| s.height).map(|h| height - h));
            for &(index, _) in group {
                indices[index] = reports.len();
            }
            reports.push(value.to_string());
            match groups.next_if(|g| next.is_none_or(|h| g[0].1 < h)) {
                Some(quiet) => group = quiet,
                None => break,
            }
        }
    }
    let mut results = String::from("[");
    for (row, i) in indices.into_iter().enumerate() {
        if row != 0 {
            results.push(',');
        }
        results.push_str(&reports[i]);
    }
    results.push(']');
    Ok(results)
}

/// Quality samples are already in clock order, including duplicate times
/// on short windows. Keep the last event stamp through quiet intervals.
pub(super) fn by_time(session: &Session, options: &str, times: Vec<u64>) -> PyResult<String> {
    if !times.is_sorted() {
        return Err(PyValueError::new_err("sample times must be ordered"));
    }
    let request = tools::parse(options)?;
    if times.is_empty() {
        request
            .validate(session.scale)
            .map_err(PyValueError::new_err)?;
        return Ok("[]".into());
    }
    let mut replay = Replay::new(session.seed.clone(), &session.events, session.cfg);
    // A quiet sample has the same book and last event stamp. Keep just
    // one encoded report, including the undated seed before the first event.
    let mut previous = String::new();
    let mut results = String::from("[");
    for time in times {
        let stamp =
            advance_through_unverified(&mut replay, At::TimeNs(time)).map_err(super::err)?;
        if previous.is_empty() || stamp.is_some() {
            previous = cost_value(replay.book(), session.scale, &request, stamp)?.to_string();
        }
        if results.len() > 1 {
            results.push(',');
        }
        results.push_str(&previous);
    }
    results.push(']');
    Ok(results)
}
