//! Learn a monotone correction only from earlier, out-of-sample predictions.
use super::{HORIZON, Row, calibrate, metrics, predict};
use serde_json::{Value, json};

pub(super) fn boundary(seed: u64, span: u64, tenth: u64) -> u64 {
    seed + span / 10 * tenth + span % 10 * tenth / 10
}

pub(super) fn adjust(train: &[Row], seed: u64, span: u64, raw: &[f64]) -> (Vec<f64>, Value) {
    let mut samples = Vec::new();
    let mut folds = Vec::new();
    for (tenth, weight) in [(4, 0.25), (5, 0.5), (6, 1.)] {
        let cut = boundary(seed, span, tenth);
        let end = boundary(seed, span, tenth + 1);
        if end - cut <= HORIZON {
            continue;
        }
        let prefix = &train[..train.partition_point(|r| r.height <= cut - HORIZON)];
        if !prefix.iter().any(|r| r.filled) || !prefix.iter().any(|r| !r.filled) {
            continue;
        }
        let held = &train[train.partition_point(|r| r.height <= cut)
            ..train.partition_point(|r| r.height <= end - HORIZON)];
        if held.is_empty() {
            continue;
        }
        let p = predict(prefix, held, 8);
        samples.extend(p.into_iter().zip(held).map(|(p, r)| (p, r.filled, weight)));
        folds.push(json!({"fit_through":cut,"score_through":end,"weight":weight,"sample":super::cohort(held)}));
    }
    let hits = samples.iter().filter(|s| s.1).count();
    let active = hits >= 30 && samples.len() - hits >= 30;
    let map = if active {
        calibrate::fit(&samples)
    } else {
        calibrate::Map {
            shift: 0.,
            slope: 1.,
        }
    };
    let adjusted = raw.iter().map(|&p| map.apply(p)).collect();
    (
        adjusted,
        json!({"fitted":active,"folds":folds,"orders":samples.len(),"positives":hits,
        "shift":map.shift,"slope":map.slope,"pivot":calibrate::PIVOT}),
    )
}

pub(super) fn compare(
    test: &[Row],
    raw: &[f64],
    adjusted: &[f64],
    first: u64,
    last: u64,
    fit: &Value,
) -> Value {
    let before = metrics::reliability(test, raw);
    let after = metrics::reliability(test, adjusted);
    let brier = metrics::brier_lift(test, raw, adjusted, first, last);
    let loss = metrics::lift(test, raw, adjusted, first, last);
    let improved = before["mean_bias"]
        .as_f64()
        .zip(after["mean_bias"].as_f64())
        .is_some_and(|(a, b)| b.abs() < a.abs());
    let positive = |v: &Value| v["lower_95"].as_f64().is_some_and(|x| x > 0.);
    let clear = fit["fitted"] == true
        && test.iter().filter(|r| r.filled).count() >= 100
        && improved
        && positive(&brier)
        && positive(&loss);
    json!({"fit":fit,"raw":before,"adjusted":after,"raw_minus_adjusted_brier":brier,
        "raw_minus_adjusted_log_loss":loss,"meets_protocol":clear})
}

// A separate sequential forecast. Only consume outcomes that were fully
// observable before this decision block, including for same-height orders.
#[allow(clippy::cast_precision_loss)]
pub(super) fn online(test: &[Row], raw: &[f64], base: f64) -> (Vec<f64>, Vec<f64>) {
    let mut next = 0;
    let (mut hits, mut expected) = (0., 0.);
    test.iter()
        .zip(raw)
        .map(|(row, &p)| {
            while row.height - test[next].height > HORIZON {
                hits += f64::from(test[next].filled);
                expected += raw[next];
                next += 1;
            }
            let odds_ratio = (hits + 10.) / (expected + 10.);
            let adjusted = p * odds_ratio / (1. - p + p * odds_ratio);
            (
                adjusted.clamp(1e-9, 1. - 1e-9),
                ((hits + base) / (next as f64 + 1.)).clamp(1e-9, 1. - 1e-9),
            )
        })
        .unzip()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_completed_prior_blocks_can_change_online_probabilities() {
        let mut rows = [1, 20, 21, 21, 22].map(|height| Row {
            height,
            x: [0.; 8],
            filled: false,
        });
        let a = online(&rows, &[0.1; 5], 0.1);
        rows[0].filled = true;
        let b = online(&rows, &[0.1; 5], 0.1);
        assert_eq!(a.0[..4], b.0[..4]);
        assert_eq!(a.1[..4], b.1[..4]);
        assert!(a.0[4] < 0.1 && b.0[4] > 0.1);
    }

    #[test]
    fn purged_folds_and_active_map_are_independent_of_test_labels() {
        let mut rows: Vec<_> = (1..=1000)
            .map(|height| Row {
                height,
                x: [0.; 8],
                filled: height % 4 == 0,
            })
            .collect();
        let a = super::super::evaluate(&rows, 0, 1000, true).unwrap();
        let fit = &a["calibration"]["fit"];
        assert_eq!(fit["orders"], 240);
        assert_eq!(fit["positives"], 60);
        assert_eq!(fit["fitted"], true);
        for r in &mut rows[680..] {
            r.filled = !r.filled;
        }
        let b = super::super::evaluate(&rows, 0, 1000, true).unwrap();
        assert_eq!(*fit, b["calibration"]["fit"]);
        for i in 0..280 {
            assert_eq!(a["rows"][i]["calibrated"], b["rows"][i]["calibrated"]);
        }
    }
}
