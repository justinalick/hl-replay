//! Backtest on the public recording, including its empty chain heights.
use serde_json::{Value, json};
use std::process::Command;

#[test]
fn forecasts_verified_sol_without_order_statuses() {
    let output = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .args(["forecast", "tests/fixtures/node", "SOL", "2"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let r: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(r["train"], json!({"orders":82845,"positives":332}));
    assert_eq!(r["test"], json!({"orders":37735,"positives":94}));
    assert_eq!(r["calibration"]["fit"]["fitted"], true);
    assert_eq!(r["calibration"]["fit"]["positives"], 181);
    assert_eq!(r["calibration"]["meets_protocol"], false);
    assert!(
        (r["online"]["score"]["mean_probability"].as_f64().unwrap() - 0.003_030_24).abs() < 1e-7
    );
    assert_eq!(r["purged"], 34);
    assert_eq!(r["incomplete"], 140);
    assert!(r.get("rows").is_none());
    assert!(r.get("outcomes").is_none());
    assert_eq!(r["evidence"]["meets_protocol"], false);
    assert_eq!(r["evidence"]["beats_controls"], true);
    for control in ["constant", "shuffled"] {
        assert!(r["full"]["log_loss"].as_f64().unwrap() < r[control]["log_loss"].as_f64().unwrap());
    }
    assert!((r["full"]["log_loss"].as_f64().unwrap() - 0.013_747_47).abs() < 1e-6);
    assert!(r["queue_minus_full_log_loss"]["lower_95"].as_f64().unwrap() > 0.);
}

#[test]
fn rejects_unverified_inputs_and_unknown_options() {
    for args in [
        vec!["forecast", "tests/fixtures/node", "SOL", "7"],
        vec![
            "forecast",
            "tests/fixtures/node",
            "SOL",
            "2",
            "--outcomes",
            "--outcomes",
        ],
        vec![
            "forecast",
            "tests/fixtures/node",
            "SOL",
            "2",
            "--reconstruct",
        ],
        vec!["forecast", "tests/fixtures", "SOL", "2"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(output.stdout, b"");
    }
}

#[test]
fn sparse_gold_reports_uncertainty_and_only_complete_test_decisions() {
    let archive = std::env::temp_dir().join(format!("forecast-archive-{}", std::process::id()));
    let checkpoints = archive.join("checkpoints");
    std::fs::create_dir(&archive).unwrap();
    std::fs::create_dir(&checkpoints).unwrap();
    for entry in std::fs::read_dir("tests/fixtures/node_hip3").unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let dir = if name.to_string_lossy().contains("_l4_checkpoint") {
            &checkpoints
        } else {
            &archive
        };
        std::fs::copy(entry.path(), dir.join(name)).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .arg("forecast")
        .arg(&archive)
        .args(["xyz:GOLD", "4", "--outcomes", "--rows"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(archive).unwrap();
    assert!(output.status.success(), "{output:?}");
    let r: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(r["test"], json!({"orders":3952,"positives":1}));
    check_outcomes(&r);
    assert_eq!(r["evidence"]["meets_protocol"], false);
    assert_eq!(r["evidence"]["positive_lower_bound"], false);
    assert_eq!(r["calibration"]["fit"]["fitted"], false);
    assert_eq!(r["calibrated"], r["full"]);
    let rows = r["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3952);
    assert!(
        rows.iter()
            .all(|row| row["calibrated"] == row["full"] && row["online"].is_number())
    );
    assert_eq!(rows.iter().filter(|r| r["filled"] == true).count(), 1);
    assert!(
        rows.iter()
            .all(|r| (1_260_587_001..=1_260_589_980).contains(&r["height"].as_u64().unwrap()))
    );
}

fn check_outcomes(r: &Value) {
    let timing = &r["outcomes"];
    let orders = r["test"]["orders"].as_u64().unwrap();
    assert_eq!(timing["all"]["orders"], orders);
    let curve = timing["all"]["curve"].as_array().unwrap();
    assert_eq!(curve.len(), 20);
    assert_eq!(curve[19]["filled"], r["test"]["positives"]);
    let mut risk = orders;
    for (i, step) in curve.iter().enumerate() {
        assert_eq!(step["at_risk"], risk);
        risk = step["neither"].as_u64().unwrap();
        let mut total = 0;
        for key in ["filled", "removed", "neither"] {
            let n = |group: &str| timing[group]["curve"][i][key].as_u64().unwrap();
            assert_eq!(n("all"), n("front") + n("behind"));
            total += n("all");
        }
        assert_eq!(total, orders);
    }
}

#[test]
fn outcome_timing_matches_verified_sol_labels() {
    let output = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .args(["forecast", "tests/fixtures/node", "SOL", "2", "--outcomes"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let r: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(r["test"], json!({"orders":37735,"positives":94}));
    assert!(r.get("rows").is_none());
    check_outcomes(&r);
}
