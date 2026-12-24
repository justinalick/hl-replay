//! First observed outcomes on the fully followed forecast test cohort.
use super::{HORIZON_BLOCKS, Outcome, Row};
use serde_json::{Value, json};

#[derive(Default)]
struct Counts {
    orders: usize,
    // Per-delay increments (fills, removals). Placement block zero is excluded.
    exits: [(usize, usize); HORIZON_BLOCKS + 1],
}

impl Counts {
    fn record(&mut self, outcome: Outcome) {
        self.orders += 1;
        match outcome {
            Outcome::Fill(d) => self.exits[usize::from(d)].0 += 1,
            Outcome::Removed(d) => self.exits[usize::from(d)].1 += 1,
            Outcome::Neither => {}
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn summary(&self) -> Value {
        // Incidence uses the original cohort, not the shrinking risk set.
        let rate = |n: usize| (self.orders > 0).then_some(n as f64 / self.orders as f64);
        let mut curve = Vec::with_capacity(self.exits.len() - 1);
        let (mut filled, mut removed) = (0, 0);
        for (delay, &(fills, removals)) in self.exits.iter().enumerate().skip(1) {
            let at_risk = self.orders - filled - removed;
            filled += fills;
            removed += removals;
            curve.push(json!({
                "delay_blocks": delay, "at_risk": at_risk,
                "filled": filled, "removed": removed, "neither": self.orders - filled - removed,
                "fill_rate": rate(filled), "removal_rate": rate(removed)
            }));
        }
        json!({"orders": self.orders, "curve": curve})
    }
}

pub(super) fn report(test: &[Row], first: u64, last: u64) -> Value {
    let mut all = Counts::default();
    let mut front = Counts::default();
    let mut behind = Counts::default();
    let (mut populated, mut positive) = (0_usize, 0_usize);
    // Match the paired bootstrap's placement-height clusters, including
    // empty spans in the eligible count without walking individual heights.
    let cluster = |row: &Row| (row.height - first) / 100;
    for group in test.chunk_by(|a, b| cluster(a) == cluster(b)) {
        populated += 1;
        positive += usize::from(group.iter().any(|r| r.filled));
        for row in group {
            all.record(row.outcome);
            // x[1] is the binary indicator for zero lots ahead at placement.
            #[allow(clippy::float_cmp)]
            if row.x[1] == 1.0 {
                front.record(row.outcome);
            } else {
                behind.record(row.outcome);
            }
        }
    }
    json!({
        "all": all.summary(), "front": front.summary(), "behind": behind.summary(),
        "clusters": {"eligible": (last - first) / 100 + 1, "populated": populated, "positive": positive}
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(height: u64, front: bool, outcome: Outcome) -> Row {
        let mut x = [0.; 8];
        x[1] = f64::from(front);
        Row {
            height,
            x,
            filled: matches!(outcome, Outcome::Fill(_)),
            outcome,
        }
    }

    #[test]
    fn cumulative_exits_conserve_each_cohort_and_use_fixed_denominators() {
        let rows = [
            row(7, true, Outcome::Fill(1)),
            row(7, false, Outcome::Removed(1)),
            row(8, false, Outcome::Neither),
            row(9, true, Outcome::Fill(20)),
        ];
        let r = report(&rows, 7, 9);
        for key in ["all", "front", "behind"] {
            let orders = r[key]["orders"].as_u64().unwrap();
            let mut risk = orders;
            let curve = r[key]["curve"].as_array().unwrap();
            assert_eq!(curve.len(), 20);
            for (i, step) in curve.iter().enumerate() {
                assert_eq!(step["delay_blocks"], i + 1);
                assert_eq!(step["at_risk"], risk);
                risk = step["neither"].as_u64().unwrap();
                assert_eq!(
                    risk + step["filled"].as_u64().unwrap() + step["removed"].as_u64().unwrap(),
                    orders
                );
            }
        }
        assert_eq!(r["all"]["curve"][18]["fill_rate"], 0.25);
        assert_eq!(r["all"]["curve"][19]["fill_rate"], 0.5);
        assert_eq!(r["all"]["curve"][19]["removal_rate"], 0.25);
        assert_eq!(r["front"]["curve"][19]["filled"], 2);
        assert_eq!(r["behind"]["curve"][19]["removed"], 1);
        assert_eq!(r["behind"]["curve"][19]["neither"], 1);
    }

    #[test]
    fn empty_stratum_has_no_rates_and_sparse_clusters_use_window_anchor() {
        let rows = [
            row(110, true, Outcome::Fill(2)),
            row(110, true, Outcome::Fill(3)),
            row(111, true, Outcome::Removed(1)),
            row(411, true, Outcome::Fill(1)),
        ];
        let r = report(&rows, 11, 511);
        assert_eq!(
            r["clusters"],
            json!({"eligible": 6, "populated": 3, "positive": 2})
        );
        assert_eq!(r["all"], r["front"]);
        assert_eq!(r["behind"]["orders"], 0);
        let curve = r["behind"]["curve"].as_array().unwrap();
        assert_eq!(curve.len(), 20);
        for step in curve {
            assert_eq!(step["at_risk"], 0);
            assert_eq!(step["fill_rate"], Value::Null);
            assert_eq!(step["removal_rate"], Value::Null);
        }
    }
}
