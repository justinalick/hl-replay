//! Streaming single-market risk for Python strategy runs.

use super::{Fees, Pnl, Session, Simulator};
use pyo3::prelude::*;
use pyo3::types::PyDict;

impl Session {
    // (P&L with fees, (post-only, taker) priority fees, P&L marked at mid.)
    // Add cumulative priority fees (post-only, taker) only to a copy. The running accumulator
    // contains fill fees alone, even after a block with no new fills.
    #[allow(clippy::cast_precision_loss, clippy::type_complexity)]
    pub(super) fn value(
        &self,
        sim: &Simulator<'_>,
        mut pnl: Pnl,
    ) -> Result<(Pnl, (f64, f64), Option<Pnl>), &'static str> {
        let div = self.px_div * self.sz_div * hyperghost::priority::RATE_DENOM as f64;
        let placement = sim.try_alo_priority_fees()? as f64 / div;
        let taker = sim.taker_priority_fees()? as f64 / div;
        pnl.fees += placement + taker;
        let marked = pnl.marked_at_mid(sim.book(), self.scale);
        if !pnl.fees.is_finite() || marked.is_some_and(|p| !p.net().is_finite()) {
            return Err("nonfinite strategy valuation");
        }
        Ok((pnl, (placement, taker), marked))
    }
}

#[derive(Default)]
pub(super) struct Risk {
    pub(super) pnl: Pnl,
    max_lots: u64,
    path: Path,
}

impl Risk {
    pub(super) fn observe(
        &mut self,
        session: &Session,
        sim: &Simulator<'_>,
        fees: Fees,
    ) -> Result<(), &'static str> {
        let seen = usize::try_from(self.pnl.fills).expect("fills came from this slice");
        for fill in &sim.fills()[seen..] {
            self.pnl
                .try_add_fill(fill, sim.order(fill.id).side, fees, session.scale)?;
            self.max_lots = self.max_lots.max(self.pnl.position.unsigned_abs());
        }
        let (_, _, marked) = session.value(sim, self.pnl)?;
        self.path.record(marked.map(|p| p.net()))
    }

    #[allow(clippy::cast_precision_loss)]
    pub(super) fn report<'py>(
        &self,
        py: Python<'py>,
        sz_div: f64,
        final_net: Option<f64>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let d = PyDict::new(py);
        let p = &self.path;
        let complete = p.missing == 0;
        d.set_item("blocks", p.blocks)?;
        d.set_item("marked_blocks", p.blocks - p.missing)?;
        d.set_item("unmarked_blocks", p.missing)?;
        d.set_item("mark", "mid")?;
        d.set_item("peak_abs_position", self.max_lots as f64 / sz_div)?;
        d.set_item("observed_drawdown", p.worst)?;
        d.set_item("max_drawdown", complete.then_some(p.worst))?;
        d.set_item("peak_block", p.peak.filter(|_| complete))?;
        d.set_item("trough_block", p.trough.filter(|_| complete))?;
        d.set_item("final_net", final_net)?;
        Ok(d)
    }
}

// The seed is a valued observation at zero, before block index zero.
// Only strict improvements replace a peak or a worst drawdown.
#[derive(Default)]
struct Path {
    blocks: u64,
    missing: u64,
    high: f64,
    high_block: Option<u64>,
    worst: f64,
    peak: Option<u64>,
    trough: Option<u64>,
}

impl Path {
    fn record(&mut self, net: Option<f64>) -> Result<(), &'static str> {
        let index = self.blocks;
        self.blocks += 1;
        let Some(net) = net else {
            self.missing += 1;
            return Ok(());
        };
        let loss = self.high - net;
        if !loss.is_finite() {
            return Err("nonfinite strategy drawdown");
        }
        if net > self.high {
            self.high = net;
            self.high_block = Some(index);
        } else if loss > self.worst {
            self.worst = loss;
            self.peak = self.high_block;
            self.trough = Some(index);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Path;

    #[test]
    fn earliest_pair_including_seed_and_missing_marks() {
        let mut path = Path::default();
        for net in [Some(-2.), Some(0.), Some(-2.)] {
            path.record(net).unwrap();
        }
        assert_eq!((path.peak, path.trough), (None, Some(0)));
        for net in [Some(3.), Some(3.), None, Some(-1.), Some(-1.)] {
            path.record(net).unwrap();
        }
        assert_eq!((path.blocks, path.missing), (8, 1));
        assert_eq!((path.peak, path.trough), (Some(3), Some(6)));
        assert_eq!(path.worst.to_bits(), 4f64.to_bits());
    }

    #[test]
    fn finite_marks_can_have_unrepresentable_drawdown() {
        let mut path = Path::default();
        path.record(Some(f64::MAX)).unwrap();
        assert!(path.record(Some(-f64::MAX)).is_err());
    }
}

/// Reachable position if any subset of signed open lots executes.
/// Widen before summing so i64::MIN and aggregated gross remain representable.
#[pyfunction]
pub(super) fn lot_bounds(position: i64, leaves: Vec<i64>) -> (i128, i128, i128) {
    let mut low = i128::from(position);
    let mut high = low;
    for size in leaves {
        low += i128::from(size.min(0));
        high += i128::from(size.max(0));
    }
    (low, high, high - low)
}

#[test]
fn lot_extremes() {
    let max = i128::from(i64::MAX);
    assert_eq!(
        lot_bounds(i64::MAX, vec![i64::MIN, i64::MAX]),
        (-1, max * 2, max * 2 + 1)
    );
}
