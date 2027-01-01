//! Old and new size-precision flags must agree.
use std::process::Command;

#[test]
fn inconsistent_precision_is_an_error_in_both_argument_orders() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("archive");
    for (cmd, scale) in [("own-orders", "4"), ("extract", "xyz:GOLD=4")] {
        for reverse in [false, true] {
            let mut flags = [["--market", "xyz:GOLD=5"], ["--sz-decimals", scale]];
            if reverse {
                flags.reverse();
            }
            let mut command = Command::new(env!("CARGO_BIN_EXE_hyperghost"));
            command
                .args([cmd, "tests/fixtures/node_hip3"])
                .args(flags.into_iter().flatten());
            if cmd == "extract" {
                command.arg("--out").arg(&dest);
            } else {
                command.args(["--user", "0x0000000000000000000000000000000000000001"]);
            }
            let out = command.output().unwrap();
            assert_eq!(out.status.code(), Some(2));
            assert!(String::from_utf8_lossy(&out.stderr).contains("conflicting szDecimals"));
            assert!(!dest.exists());
        }
    }
}
