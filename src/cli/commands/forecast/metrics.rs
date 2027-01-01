//! Order-weighted scores and paired uncertainty over consecutive heights.
#![allow(clippy::cast_precision_loss)] // Counts enter floating-point averages.

use super::Row;
use serde_json::{Value, json};

fn loss(filled: bool, p: f64) -> f64 {
    if filled { -p.ln() } else { -(-p).ln_1p() }
}

fn squared_error(filled: bool, p: f64) -> f64 {
    (p - f64::from(filled)).powi(2)
}

// A single threshold has precision equal to prevalence. Weight the two
// possible errors by their counts so label order cannot change the score.
pub(super) fn constant(test: &[Row], p: f64) -> Value {
    let hits = test.iter().filter(|r| r.filled).count();
    let n = test.len() as f64;
    let mean = |error: fn(bool, f64) -> f64| {
        if hits == 0 {
            error(false, p)
        } else if hits == test.len() {
            error(true, p)
        } else {
            (hits as f64 * error(true, p) + (test.len() - hits) as f64 * error(false, p)) / n
        }
    };
    json!({
        "log_loss": mean(loss),
        "brier": mean(squared_error),
        "mean_probability": p,
        "average_precision": (hits > 0).then_some(hits as f64 / n)
    })
}

pub(super) fn score(test: &[Row], probabilities: &[f64]) -> Value {
    if let Some((&p, rest)) = probabilities.split_first()
        && rest.iter().all(|q| q.to_bits() == p.to_bits())
    {
        return constant(test, p);
    }
    let n = test.len() as f64;
    let mut ranked = Vec::with_capacity(test.len());
    let (mut log_loss, mut brier) = (0.0, 0.0);
    for (row, &p) in test.iter().zip(probabilities) {
        log_loss += loss(row.filled, p);
        brier += squared_error(row.filled, p);
        ranked.push((p, row.filled));
    }

    // Each distinct threshold contributes its precision times its recall gain.
    ranked.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
    let mut seen = 0;
    let mut positives = 0;
    let mut weighted = 0.0;
    for group in ranked.chunk_by(|a, b| a.0.total_cmp(&b.0).is_eq()) {
        let hits = group.iter().filter(|(_, filled)| *filled).count();
        positives += hits;
        seen += group.len();
        weighted += hits as f64 * positives as f64 / seen as f64;
    }
    json!({
        "log_loss": log_loss / n,
        "brier": brier / n,
        "mean_probability": probabilities.iter().sum::<f64>() / n,
        "average_precision": (positives > 0).then_some(weighted / positives as f64)
    })
}

pub(super) fn reliability(test: &[Row], probabilities: &[f64]) -> Value {
    // Lower-inclusive bins, including the upper endpoint only in the last bin.
    const EDGES: [f64; 9] = [0., 0.001, 0.005, 0.01, 0.05, 0.1, 0.25, 0.5, 1.];
    let mut counts = [(0_usize, 0_usize, 0.0); EDGES.len() - 1];
    for (row, &p) in test.iter().zip(probabilities) {
        let i = EDGES[1..EDGES.len() - 1].partition_point(|&edge| edge <= p);
        let (orders, positives, expected) = &mut counts[i];
        *orders += 1;
        *positives += usize::from(row.filled);
        *expected += p;
    }
    let mut bins = Vec::new();
    let (mut hits, mut signed, mut absolute) = (0, 0., 0.);
    for (i, (orders, positives, expected)) in counts.into_iter().enumerate() {
        if orders == 0 {
            continue;
        }
        let gap = expected - positives as f64;
        hits += positives;
        signed += gap;
        absolute += gap.abs();
        bins.push(json!({
            "lower": EDGES[i], "upper": EDGES[i+1],
            "orders": orders, "positives": positives,
            "mean_probability": expected / orders as f64,
            "observed_rate": positives as f64 / orders as f64
        }));
    }
    let n = test.len() as f64;
    json!({"observed_rate":hits as f64/n, "mean_bias":signed/n, "ece":absolute/n, "bins":bins})
}

// Fixed SplitMix64 stream for reproducible paired comparisons.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn interval(clusters: &[(f64, usize)], count: u64) -> Option<[f64; 2]> {
    if clusters.len() < 10 {
        return None;
    }
    // Include empty clusters without allocating or iterating over long gaps.
    // The number of empty draws before a populated draw is geometric.
    let log_empty = (-(clusters.len() as f64 / count as f64)).ln_1p();
    let mut state = 42;
    let mut draws = Vec::with_capacity(1000);
    for _ in 0..1000 {
        let (mut sum, mut rows) = (0.0, 0_usize);
        let mut remaining = count;
        while remaining > 0 {
            if (clusters.len() as u64) < count {
                let u = (next(&mut state) as f64 + 1.0) / (u64::MAX as f64 + 1.0);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let skip = (u.ln() / log_empty) as u64;
                if skip >= remaining {
                    break;
                }
                remaining -= skip;
            }
            let index = next(&mut state) % clusters.len() as u64;
            let (delta, size) = clusters[usize::try_from(index).expect("index within clusters")];
            sum += delta;
            rows += size;
            remaining -= 1;
        }
        if rows == 0 {
            return None;
        }
        draws.push(sum / rows as f64);
    }
    draws.sort_unstable_by(f64::total_cmp);
    Some([draws[24], draws[974]]) // nearest-rank percentiles
}

pub(super) fn lift(test: &[Row], baseline: &[f64], model: &[f64], first: u64, last: u64) -> Value {
    paired_lift(test, baseline, model, first, last, loss)
}

pub(super) fn brier_lift(
    test: &[Row],
    baseline: &[f64],
    model: &[f64],
    first: u64,
    last: u64,
) -> Value {
    paired_lift(test, baseline, model, first, last, squared_error)
}

fn paired_lift(
    test: &[Row],
    baseline: &[f64],
    model: &[f64],
    first: u64,
    last: u64,
    error: fn(bool, f64) -> f64,
) -> Value {
    let cluster = |row: &Row| (row.height - first) / 100;
    let mut deltas = test
        .iter()
        .zip(baseline)
        .zip(model)
        .map(|((row, &b), &p)| error(row.filled, b) - error(row.filled, p));
    let clusters: Vec<_> = test
        .chunk_by(|a, b| cluster(a) == cluster(b))
        .map(|group| (deltas.by_ref().take(group.len()).sum::<f64>(), group.len()))
        .collect();
    let bounds = interval(&clusters, (last - first) / 100 + 1);
    json!({
        "estimate": clusters.iter().map(|c| c.0).sum::<f64>() / test.len() as f64,
        "lower_95": bounds.map(|b| b[0]),
        "upper_95": bounds.map(|b| b[1])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(height: u64, filled: bool) -> Row {
        Row {
            outcome: super::super::Outcome::Neither,
            height,
            filled,
            x: [0.0; 8],
        }
    }

    #[test]
    fn ties_share_a_threshold_and_empty_recall_is_undefined() {
        let rows = [row(1, true), row(1, false), row(2, true)];
        let metrics = score(&rows, &[0.75, 0.75, 0.25]);
        assert!((metrics["average_precision"].as_f64().unwrap() - 7.0 / 12.0).abs() < 1e-12);
        let negative = score(&rows[1..2], &[0.5]);
        assert!(negative["average_precision"].is_null());
        assert_eq!(negative["brier"], 0.25);
        assert_eq!(negative["log_loss"], 2.0_f64.ln());
    }

    #[test]
    fn constant_control_preserves_the_training_rate_and_ignores_label_order() {
        let p = 332.5 / 82_846.;
        let mut rows: Vec<_> = (0..37_735).map(|i| row(i, i < 94)).collect();
        let predictions = vec![p; rows.len()];
        let score_a = score(&rows, &predictions);
        assert_eq!(score_a["mean_probability"], p);
        assert_eq!(score_a["average_precision"], 94. / 37_735.);
        rows.reverse();
        assert_eq!(score_a, score(&rows, &predictions));
        for filled in [false, true] {
            let perfect = score(&[row(1, filled)], &[f64::from(filled)]);
            assert_eq!(perfect["log_loss"], 0.);
            assert_eq!(perfect["brier"], 0.);
        }
    }

    #[test]
    fn reliability_weights_orders_and_assigns_edges_once() {
        let edges = [0., 0.001, 0.005, 0.01, 0.05, 0.1, 0.25, 0.5];
        let report = reliability(&vec![row(1, false); 8], &edges);
        let bins = report["bins"].as_array().unwrap();
        assert_eq!(bins.len(), edges.len());
        for (bin, lower) in bins.iter().zip(edges) {
            assert_eq!(bin["lower"], lower);
            assert_eq!(bin["orders"], 1);
        }
        let rows = [row(1, false), row(2, true), row(3, true), row(4, true)];
        let r = reliability(&rows, &[0.25, 0.5, 0.75, 1.]);
        assert_eq!(r["observed_rate"], 0.75);
        assert_eq!(r["mean_bias"], -0.125);
        assert_eq!(r["ece"], 0.25);
        assert_eq!(r["bins"].as_array().unwrap().len(), 2);
        assert_eq!(r["bins"][1]["positives"], 3);
    }

    #[test]
    fn brier_lift_is_positive_for_improved_predictions() {
        let rows: Vec<_> = (0..10).map(|i| row(i * 100, false)).collect();
        let better = brier_lift(&rows, &[0.5; 10], &[0.25; 10], 0, 999);
        let worse = brier_lift(&rows, &[0.25; 10], &[0.5; 10], 0, 999);
        for key in ["estimate", "lower_95", "upper_95"] {
            assert_eq!(better[key], 0.1875);
            assert_eq!(worse[key], -0.1875);
        }
    }

    /// The geometric skip over empty clusters must give the same interval
    /// as drawing every cluster, empty or not, one at a time. Constant
    /// deltas cannot show this, because every resample then has the same
    /// ratio; dropping or mis-weighting the empty clusters changes the width.
    #[test]
    fn empty_clusters_match_a_naive_bootstrap() {
        // 12 populated clusters of 36, with varying sums and row counts.
        let clusters: Vec<(f64, usize)> = (0..12_u32)
            .map(|i| {
                let rows = 1 + (i as usize * 7) % 5;
                (f64::from(i * i % 11) - 4.0 + 0.3 * rows as f64, rows)
            })
            .collect();
        let count = 36_u64;
        let [lower, upper] = interval(&clusters, count).unwrap();

        let mut state = 7;
        let mut draws = Vec::new();
        while draws.len() < 40_000 {
            let (mut sum, mut rows) = (0.0, 0);
            for _ in 0..count {
                let index = usize::try_from(next(&mut state) % count).unwrap();
                if let Some(&(delta, size)) = clusters.get(index) {
                    sum += delta;
                    rows += size;
                }
            }
            if rows > 0 {
                draws.push(sum / rows as f64);
            }
        }
        draws.sort_unstable_by(f64::total_cmp);
        let (want_lower, want_upper) = (draws[999], draws[38_999]);
        let width = want_upper - want_lower;
        assert!(width > 0.5, "{want_lower} {want_upper}");
        assert!(
            (lower - want_lower).abs() < 0.08 * width,
            "{lower} vs {want_lower}"
        );
        assert!(
            (upper - want_upper).abs() < 0.08 * width,
            "{upper} vs {want_upper}"
        );
    }

    #[test]
    fn sparse_cluster_bounds_require_support_and_are_paired() {
        let rows: Vec<_> = (0..10).map(|i| row(i * 100, true)).collect();
        let small = lift(&rows[..9], &[0.25; 9], &[0.5; 9], 0, 999);
        assert!(small["lower_95"].is_null());
        let paired = lift(&rows, &[0.25; 10], &[0.5; 10], 0, u64::MAX);
        for key in ["estimate", "lower_95", "upper_95"] {
            assert!((paired[key].as_f64().unwrap() - 2.0_f64.ln()).abs() < 1e-12);
        }
    }
}
