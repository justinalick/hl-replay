//! Recorded order outcomes on the public node fixture.
use std::process::{Command, Output};

use serde_json::{Value, json};

fn holdout(dir: &str, coin: &str, decimals: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hl-replay"))
        .args(["holdout", dir, coin, decimals])
        .output()
        .unwrap()
}

#[test]
fn reports_verified_recording_with_fill_and_timing_denominators() {
    let output = holdout("tests/fixtures/node_hip3", "xyz:GOLD", "4");
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["window"]["blocks"], 10_000);
    assert_eq!(report["window"]["verified_to"], 1_260_590_000);
    assert_eq!(report["window"]["checkpoints_checked"], 1);
    assert_eq!(
        report["coverage"],
        json!({
            "distinct_added": 15265, "eligible": 14340, "within_one_block": 553, "other_ineligible": 372
        })
    );
    assert_eq!(report["by_tif"]["alo"]["scored"], 14302);
    assert_eq!(report["by_tif"]["gtc"]["scored"], 38);
    assert_eq!(report["by_tif"]["gtc"]["lots"]["recorded"], 0);
    assert_eq!(
        report["visibility"],
        json!({"alo_orders_with_same_block_flow":7})
    );
    let outcomes = &report["by_tif"]["alo"];
    assert!(report.get("outcomes").is_none());
    assert_eq!(outcomes["excluded_crossing"], 0);
    assert_eq!(outcomes["live_at_end"], 417);
    assert_eq!(
        outcomes["orders"],
        json!({
            "both_filled": 5, "recorded_only": 42, "predicted_only": 0, "neither": 14255,
            "equal_positive_lots": 1
        })
    );
    assert_eq!(
        outcomes["lots"],
        json!({
            "recorded": 39066, "predicted": 10926, "sum_absolute_error": 28140
        })
    );
    assert_eq!(
        outcomes["first_fill"],
        json!({
            "compared": 5, "twin_earlier": 0, "same_block": 3, "twin_later": 2
        })
    );
}

#[test]
fn absent_statuses_and_invalid_scales_cannot_yield_results() {
    for (dir, coin, decimals, reason) in [
        ("tests/fixtures/node", "SOL", "2", "order statuses"),
        ("tests/fixtures/node_hip3", "xyz:GOLD", "7", "szDecimals"),
    ] {
        let output = holdout(dir, coin, decimals);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert_eq!(output.stdout, b"");
        assert!(String::from_utf8_lossy(&output.stderr).contains(reason));
    }
}

#[test]
fn mismatched_end_checkpoint_suppresses_the_report() {
    let source = std::path::Path::new("tests/fixtures/node_hip3");
    let temp = std::env::temp_dir().join(format!("hl-holdout-{}", std::process::id()));
    std::fs::create_dir(&temp).unwrap();
    for file in std::fs::read_dir(source).unwrap() {
        let file = file.unwrap();
        let name = file.file_name();
        if name.to_string_lossy().contains("_node_") {
            std::fs::copy(file.path(), temp.join(name)).unwrap();
        }
    }
    // Present the original book as the end book too, at the correct height.
    let seed = "xyzGOLD_1260580000_l4_checkpoint.json.gz";
    let end = "xyzGOLD_1260590000_l4_checkpoint.json.gz";
    for name in [seed, end] {
        std::fs::copy(source.join(seed), temp.join(name)).unwrap();
    }
    let output = holdout(temp.to_str().unwrap(), "xyz:GOLD", "4");
    std::fs::remove_dir_all(temp).unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(output.stdout, b"");
    assert!(String::from_utf8_lossy(&output.stderr).contains("checkpoint verification"));
}
