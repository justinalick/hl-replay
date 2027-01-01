//! Order latency must not drop an explicitly selected fills file.
use std::process::Command;
#[test]
fn order_latency_does_not_drop_explicit_fills() {
    let out = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .args([
            "order-latency",
            "tests/fixtures/node_hip3",
            "--market",
            "xyz:GOLD",
            "--sent",
            "missing.csv",
            "--fills",
            "alternative",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("directory or explicit files"));
}
