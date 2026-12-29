//! Recorded order outcomes on the public node fixture.
use std::process::{Command, Output};

use serde_json::{Value, json};

fn holdout(dir: &str, coin: &str, decimals: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .args(["holdout", dir, coin, decimals])
        .output()
        .unwrap()
}

#[test]
fn reports_verified_recording_with_fill_and_timing_denominators() {
    let output = holdout("tests/fixtures/node_hip3", "xyz:GOLD", "4");
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report.get("reconstruction").is_none());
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
    let forecast = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .args(["forecast", temp.to_str().unwrap(), "xyz:GOLD", "4"])
        .output()
        .unwrap();
    let historical = holdout(temp.to_str().unwrap(), "xyz:GOLD", "4");
    std::fs::remove_dir_all(temp).unwrap();
    for output in [historical, forecast] {
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert_eq!(output.stdout, b"");
        let says = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(says.contains("checkpoint verification"));
        // Which check failed, and where.
        assert!(
            says.contains("book after block 1260590000 differs"),
            "{says}"
        );
    }
}

#[test]
fn reconstruction_keeps_submitted_and_observed_results_separate() {
    let dir = "tests/fixtures/node_hip3";
    let replica = format!("{dir}/xyzGOLD_1260580001_1260590000_replica_cmds.jsonl.gz");
    let output = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .args([
            "holdout",
            dir,
            "xyz:GOLD",
            "4",
            "--reconstruct",
            "--replica",
            &replica,
            "--asset",
            "110003",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["by_tif"]["alo"]["orders"]["both_filled"], 5);
    let reconstructed = &report["reconstruction"];
    let tape = &reconstructed["crossed_tape"];
    assert_eq!(tape["coverage"]["crossed_prints"], 87);
    assert_eq!(tape["coverage"]["twap_prints"], 66);
    assert_eq!(tape["all_queues"]["input_lots"], 41139);
    assert_eq!(tape["all_queues"]["unassigned_lots"], 0);
    assert_eq!(tape["alo"]["equal_positive_lots"], 47);
    assert_eq!(tape["alo"]["first_fill_same_block"], 47);
    assert_eq!(tape["alo"]["lots"]["sum_absolute_error"], 0);
    assert_eq!(tape["alo"]["lots"]["matched"], 39066);
    let submitted = &reconstructed["submitted"];
    assert_eq!(submitted["coverage"]["command_blocks"], 4920);
    assert_eq!(submitted["coverage"]["zero_requests"], 5);
    assert_eq!(
        submitted["coverage"]["skipped_actions_all_assets"]["modify_or_batch"],
        819
    );
    assert_eq!(submitted["alo"]["both_filled"], 16);
    assert_eq!(submitted["alo"]["equal_positive_lots"], 12);
    assert_eq!(submitted["alo"]["first_fill_same_block"], 14);
    assert_eq!(submitted["alo"]["lots"]["matched"], 30974);
    assert_eq!(submitted["alo"]["lots"]["sum_absolute_error"], 8095);
    for variant in [tape, submitted] {
        assert_eq!(variant["alo"]["scored"], 14302);
        assert_eq!(variant["alo"]["reconstructed_only"], 0);
        assert_eq!(variant["alo"]["lots"]["capped"], 0);
        assert_eq!(variant["abstained_blocks"], 0);
    }
}
