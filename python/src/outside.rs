//! Block times for `hyperghost.outside`: when each replayed block was
//! stamped, and when the node that recorded it had written it.
use std::path::PathBuf;

use hyperghost::node;
use hyperghost::order_latency::{Basis, scan};
use hyperghost::replay::next_block;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use super::{Session, err};

/// Stamps of the replayed blocks (those that touch the coin), in order,
/// and, when `diffs` names the node files they came from, the node's write
/// time of each. Write times never go back: a block is seen no earlier
/// than the one before it. `None` when the lines carry no write time.
/// With `include_end`, append the verified checkpoint's receipt to the
/// writes only. This includes quiet blocks after the last coin event.
#[pyfunction]
#[pyo3(signature = (session, diffs = None, *, include_end = false))]
pub(super) fn block_clock(
    py: Python<'_>,
    session: PyRef<'_, Session>,
    diffs: Option<Vec<PathBuf>>,
    include_end: bool,
) -> PyResult<(Vec<u64>, Option<Vec<u64>>)> {
    let s: &Session = &session;
    py.detach(|| {
        // Sessions are reconciled on load. The clock needs only event
        // boundaries, so avoid cloning and rebuilding the order book.
        let (mut heights, mut stamps) = (Vec::new(), Vec::new());
        let mut offset = 0;
        while let Some(b) = next_block(&s.events, offset, 0) {
            if diffs.is_some() {
                heights.push(b.height);
            }
            stamps.push(b.ts_ns);
            offset = b.end;
        }
        let Some(diffs) = diffs else {
            return Ok((stamps, None));
        };
        let none = std::collections::HashSet::<u64>::new();
        // A late write, even to a quiet block before the seed, holds back
        // its successors. Missing write times after the verified end must
        // not invalidate the clock of this replay.
        let input = node::open_many(&diffs).map_err(err)?;
        let clock = match s.node_bounds {
            Some((_, end)) => {
                hyperghost::order_latency::scan_window(input, None, "", &none, &(0..=end))
            }
            None => scan(input, None, "", &none),
        }
        .map_err(err)?
        .chain_clock(Some(Basis::NodeWrite));
        if clock.basis() != Basis::NodeWrite {
            return Ok((stamps, None));
        }
        if include_end {
            heights.push(s.node_bounds.map(|(_, end)| end));
        }
        let mut last = 0;
        let written = heights
            .iter()
            .map(|h| {
                let at = h
                    .and_then(|h| clock.seen_ns(h))
                    .ok_or_else(|| PyValueError::new_err("a replayed block is not in the diffs"))?;
                last = last.max(at);
                Ok(last)
            })
            .collect::<PyResult<Vec<_>>>()?;
        Ok((stamps, Some(written)))
    })
}
