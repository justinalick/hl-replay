#![cfg(feature = "analytics")]
//! Installed-style public entry points, without a node or a working tree.
use std::process::Command;

#[test]
fn cli_depth() {
    let cli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_hl-replay"))
            .args(args)
            .output()
            .unwrap()
    };
    let result = cli(&[
        "cost", "--demo", "SOL", "--side", "buy", "--size", "100", "--json",
    ]);
    assert!(result.status.success());
    let v: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(v["vwap"], 100.01);
    assert_eq!(v["synthetic"], true);
    assert_eq!(
        cli(&[
            "cost",
            "--demo",
            "SOL",
            "--side",
            "sell",
            "--quote-budget",
            "1"
        ])
        .status
        .code(),
        Some(2)
    );
}
