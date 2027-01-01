//! Chronological, fixed-horizon maker fill backtest on verified node data.
mod calibrate;
mod metrics;
mod model;
mod outcomes;
mod rows;
mod validation;

use hyperghost::node::verified_replay;
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Loaded, Market, Source, Window};
use serde_json::{Value, json};

const HORIZON_BLOCKS: usize = 20;
const HORIZON: u64 = HORIZON_BLOCKS as u64;

/// First subsequent event within the horizon. Used only for reporting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Neither,
    Fill(u8),
    Removed(u8),
}

#[derive(Clone, Debug, PartialEq)]
struct Row {
    height: u64,
    x: [f64; 8],
    filled: bool,
    outcome: Outcome,
}

fn predict(train: &[Row], test: &[Row], features: usize) -> Vec<f64> {
    let model = model::fit(train, features);
    test.iter().map(|r| model.predict(&r.x)).collect()
}

fn shuffled_control(train: &[Row], test: &[Row]) -> Vec<f64> {
    // Fixed-seed Fisher-Yates on training labels only. Preserve prevalence.
    let mut rows = train.to_vec();
    let mut seed = 42_u64;
    for i in (1..rows.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let j = usize::try_from(seed % (i as u64 + 1)).expect("bounded by i");
        let (left, right) = rows.split_at_mut(i);
        if j < i {
            std::mem::swap(&mut left[j].filled, &mut right[0].filled);
        }
    }
    predict(&rows, test, 8)
}

fn cohort(rows: &[Row]) -> Value {
    json!({"orders":rows.len(), "positives":rows.iter().filter(|r|r.filled).count()})
}

#[allow(clippy::cast_precision_loss)]
fn evaluate(
    rows: &[Row],
    seed: u64,
    end: u64,
    details: bool,
    timing: bool,
) -> Result<Value, String> {
    let span = end.checked_sub(seed).ok_or("invalid verified range")?;
    let split = validation::boundary(seed, span, 7);
    if split - seed <= HORIZON || end - split <= HORIZON {
        return Err("verified window too short for 20-block forecasts".into());
    }
    let train = &rows[..rows.partition_point(|r| r.height <= split - HORIZON)];
    let start = rows.partition_point(|r| r.height <= split);
    let stop = rows.partition_point(|r| r.height <= end - HORIZON);
    let test = &rows[start..stop];
    if train.is_empty() || test.is_empty() {
        return Err("need newly resting orders in both forecast periods".into());
    }

    let base =
        (train.iter().filter(|r| r.filled).count() as f64 + 0.5) / (train.len() as f64 + 1.0);
    let queue = predict(train, test, 2);
    let full = predict(train, test, 8);
    let (adjusted, fit) = validation::adjust(train, seed, span, &full);
    let (online, rate) = validation::online(test, &full, base);
    let lift = metrics::lift(test, &queue, &full, split + 1, end - HORIZON);
    let mut report = json!({
        "horizon_blocks": HORIZON,
        "window":{"seed_height":seed, "train_through":split,"verified_to":end},
        "train":cohort(train), "test":cohort(test),
        "purged": start-train.len(), "incomplete":rows.len()-stop,
        "constant":metrics::score(test,&vec![base;test.len()]),
        "queue":metrics::score(test,&queue),
        "full":metrics::score(test,&full),
        "online":{
            "score":metrics::score(test,&online),
            "expanding_rate":metrics::score(test,&rate),
            "reliability":metrics::reliability(test,&online),
            "raw_minus_online_brier":metrics::brier_lift(test,&full,&online,split+1,end-HORIZON),
            "raw_minus_online_log_loss":metrics::lift(test,&full,&online,split+1,end-HORIZON)
        },
        "calibrated":metrics::score(test,&adjusted),
        "calibration":validation::compare(test,&full,&adjusted,split+1,end-HORIZON,&fit),
        "shuffled":metrics::score(test,&shuffled_control(train,test)),
        "queue_minus_full_log_loss":lift
    });
    let beats_controls = ["constant", "shuffled"].iter().all(|&control| {
        report["full"]["log_loss"]
            .as_f64()
            .zip(report[control]["log_loss"].as_f64())
            .is_some_and(|(full, baseline)| full < baseline)
    });
    let supported = report["test"]["positives"]
        .as_u64()
        .is_some_and(|n| n >= 100);
    let beats_queue = lift["lower_95"].as_f64().is_some_and(|bound| bound > 0.);
    report["evidence"] = json!({
        "minimum_test_positives": 100,
        "enough_positives": supported,
        "beats_controls": beats_controls,
        "positive_lower_bound": beats_queue,
        "meets_protocol": supported && beats_controls && beats_queue
    });
    if timing {
        report["outcomes"] = outcomes::report(test, split + 1, end - HORIZON);
    }
    if details {
        report["rows"] = Value::Array(test.iter().zip(queue).zip(full).zip(adjusted).zip(online).map(|((((r,q),p),a),o)| {
            json!({"height":r.height, "queue":q, "full":p, "calibrated":a, "online":o, "filled":r.filled})
        }).collect());
    }
    Ok(report)
}

pub(super) fn run(args: &[String]) -> Result<bool, String> {
    let [dir, coin, decimals, rest @ ..] = args else {
        return Err("expected forecast DIR COIN SZ_DECIMALS [--rows] [--outcomes]".into());
    };
    let (mut details, mut timing) = (false, false);
    for flag in rest {
        match flag.as_str() {
            "--rows" if !details => details = true,
            "--outcomes" if !timing => timing = true,
            "--rows" | "--outcomes" => return Err(format!("duplicate forecast option {flag}")),
            _ => {
                return Err(format!(
                    "unknown forecast option {flag}, expected --rows or --outcomes"
                ));
            }
        }
    }
    let decimals = decimals
        .parse::<u32>()
        .ok()
        .filter(|&d| d <= 6)
        .ok_or("szDecimals must be 0 through 6")?;
    let loaded = super::node_dir(dir)
        .load(&Market::perp(coin, decimals), Window::default())
        .map_err(|e| e.to_string())?;
    crate::cli::warn_beyond_data(&loaded);
    let Loaded::Node { data, checkpoints } = loaded else {
        return Err("expected node recording".into());
    };
    let (verified, report) = verified_replay(&data, &checkpoints, ReplayConfig::default())
        .map_err(|e| format!("node recording failed checkpoint verification: {e}"))?;
    let replay = verified.into_replay();
    let rows = rows::extract(replay.book(), replay.events(), HORIZON)?;
    let mut result = evaluate(
        &rows,
        checkpoints[0].height,
        report.verified_to,
        details,
        timing,
    )?;
    result["sz_decimals"] = json!(data.scale.sz_decimals);
    result["window"]["checkpoints_checked"] = json!(report.checkpoints_checked);
    result["window"]["checkpoints_beyond_data"] = json!(report.checkpoints_beyond_data);
    result["coin"] = json!(coin);
    reportln!("{result}");
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_excludes_both_incomplete_windows_and_test_labels_cannot_change_probabilities() {
        let mut rows: Vec<_> = (1..=100)
            .map(|height| Row {
                outcome: Outcome::Neither,
                height,
                x: [f64::from(height % 2 == 0); 8],
                filled: height % 3 == 0,
            })
            .collect();
        let report = evaluate(&rows, 0, 100, true, false).unwrap();
        assert!(report.get("outcomes").is_none());
        assert_eq!(report["train"]["orders"], 50);
        assert_eq!(report["purged"], 20);
        assert_eq!(report["test"]["orders"], 10);
        assert_eq!(report["incomplete"], 20);
        assert_eq!(report["rows"][0]["height"], 71);
        assert_eq!(report["rows"][9]["height"], 80);
        for r in &mut rows[50..] {
            r.filled = !r.filled;
        }
        let altered = evaluate(&rows, 0, 100, true, false).unwrap();
        for i in 0..10 {
            for key in ["queue", "full", "calibrated"] {
                assert_eq!(report["rows"][i][key], altered["rows"][i][key]);
            }
        }
        assert!(evaluate(&rows, 0, 50, false, false).is_err());
        assert!(evaluate(&[], 0, 100, false, false).is_err());
    }
}
