//! Depth survival on two cursors over the same immutable recording.

use super::{Book, Event, EventKind, Session, Side, Sz, err};
use hyperghost::BookError;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

// Keep per-order values only for one batch. Python sums them in FIFO order
// with the same version-specific float summation as the frame fallback.
type Sample = (u64, usize, &'static str, Vec<f64>, Vec<f64>);

struct Cursor {
    book: Book,
    next: usize,
    // Only the leading cursor needs birth offsets for currently live adds.
    births: Option<HashMap<u64, usize>>,
}

impl Cursor {
    // Match replay::next_block even when adjacent heights share a timestamp.
    fn advance(&mut self, events: &[Event]) -> Result<Option<u64>, BookError> {
        let Some(first) = events.get(self.next) else {
            return Ok(None);
        };
        for e in &events[self.next..] {
            if e.ts_ns != first.ts_ns || e.block != first.block {
                break;
            }
            self.book.apply(e)?;
            if let Some(births) = &mut self.births {
                match e.kind {
                    EventKind::Add { .. } => {
                        births.insert(e.oid, self.next);
                    }
                    EventKind::Remove { .. } => {
                        births.remove(&e.oid);
                    }
                    _ => {}
                }
            }
            self.next += 1;
        }
        Ok(Some(first.ts_ns))
    }
}

#[pyclass]
pub(super) struct Samples {
    events: Arc<Vec<Event>>,
    start: Cursor,
    end: Cursor,
    block: usize,
    levels: usize,
    every: usize,
    divisor: f64,
}

impl Samples {
    pub(super) fn new(s: &Session, blocks: usize, levels: usize, every: usize) -> PyResult<Self> {
        if blocks == 0 || levels == 0 || every == 0 {
            return Err(PyValueError::new_err(
                "blocks, levels and every must be at least 1",
            ));
        }
        if s.events.is_empty() {
            return Err(PyValueError::new_err("the replay has no events"));
        }
        let cursor = || Cursor {
            book: s.seed.clone(),
            next: 0,
            births: None,
        };
        let mut end = cursor();
        end.births = Some(HashMap::new());
        for _ in 0..blocks {
            if end.advance(&s.events).map_err(err)?.is_none() {
                break;
            }
        }
        Ok(Self {
            events: Arc::clone(&s.events),
            start: cursor(),
            end,
            block: 0,
            levels,
            every,
            divisor: s.sz_div,
        })
    }

    #[allow(clippy::cast_precision_loss)]
    fn batch(&mut self) -> Result<Vec<Sample>, BookError> {
        let mut out = Vec::new();
        let mut orders = 0;
        // Bound temporary storage by a batch plus one full sampled book,
        // independently of the length of the window and the lookahead.
        while out.len() < 512 && orders < 8192 && self.end.advance(&self.events)?.is_some() {
            let Some(ts) = self.start.advance(&self.events)? else {
                break;
            };
            let i = self.block;
            self.block += 1;
            if !i.is_multiple_of(self.every) {
                continue;
            }
            for (side, label) in [(Side::Bid, "bid"), (Side::Ask, "ask")] {
                let mut original = Vec::new();
                let mut remaining = Vec::new();
                for (px, level) in self.start.book.levels_best_first(side).take(self.levels) {
                    // Stream the FIFO queue directly into the two output columns.
                    original.reserve(level.count as usize);
                    remaining.reserve(level.count as usize);
                    for (id, sz) in self.start.book.iter_level_orders(side, px) {
                        // An ID added after the sampled cut is a replacement.
                        let later = if self
                            .end
                            .births
                            .as_ref()
                            .and_then(|b| b.get(&id))
                            .is_some_and(|&offset| offset >= self.start.next)
                        {
                            Sz(0)
                        } else {
                            self.end.book.size_of(id).unwrap_or(Sz(0))
                        };
                        original.push(sz.0 as f64 / self.divisor);
                        remaining.push(later.min(sz).0 as f64 / self.divisor);
                    }
                }
                orders += original.len();
                out.push((ts, i, label, original, remaining));
            }
        }
        Ok(out)
    }
}

#[pymethods]
impl Samples {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__(&mut self, py: Python<'_>) -> PyResult<Option<Vec<Sample>>> {
        let batch = py.detach(|| self.batch()).map_err(err)?;
        Ok((!batch.is_empty()).then_some(batch))
    }
}
