//! Backtest on the public recording, including its empty chain heights.
use serde_json::{Value, json};
use std::process::Command;

#[test]
fn forecasts_verified_sol_without_order_statuses() {
    let output = Command::new(env!("CARGO_BIN_EXE_hl-replay"))
        .args(["forecast", "tests/fixtures/node", "SOL", "2"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let r: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(r["train"], json!({"orders":82845,"positives":332}));
    assert_eq!(r["test"], json!({"orders":37735,"positives":94}));
    assert_eq!(r["purged"], 34);
    assert_eq!(r["incomplete"], 140);
    assert!(r.get("rows").is_none());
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
            "--reconstruct",
        ],
        vec!["forecast", "tests/fixtures", "SOL", "2"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_hl-replay"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(output.stdout, b"");
    }
}
