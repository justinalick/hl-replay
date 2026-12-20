//! Order-weighted scores and paired uncertainty over consecutive heights.
#![allow(clippy::cast_precision_loss)] // Counts enter floating-point averages.

use super::Row;
use serde_json::{Value, json};

fn loss(filled: bool, p: f64) -> f64 {
    if filled { -p.ln() } else { -(-p).ln_1p() }
}

pub(super) fn score(test: &[Row], probabilities: &[f64]) -> Value {
    let n = test.len() as f64;
    let mut ranked = Vec::with_capacity(test.len());
    let (mut log_loss, mut brier) = (0.0, 0.0);
    for (row, &p) in test.iter().zip(probabilities) {
        log_loss += loss(row.filled, p);
        brier += (p - f64::from(row.filled)).powi(2);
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
        "average_precision": (positives > 0).then(|| weighted / positives as f64)
    })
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
    let cluster = |row: &Row| (row.height - first) / 100;
    let mut deltas = test
        .iter()
        .zip(baseline)
        .zip(model)
        .map(|((row, &b), &p)| loss(row.filled, b) - loss(row.filled, p));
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
