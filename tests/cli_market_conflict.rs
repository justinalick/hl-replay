//! Single-market reports cannot discard a requested market.
use std::process::Command;

#[test]
fn single_market_commands_reject_conflicting_symbols() {
    for args in [
        &[
            "order-latency",
            "tests/fixtures/node_hip3",
            "--market",
            "xyz:GOLD",
            "--coin",
            "BTC",
            "--sent",
            "absent.csv",
        ][..],
        &[
            "order-latency",
            "tests/fixtures/node_hip3",
            "--coin",
            "BTC",
            "--market",
            "xyz:GOLD",
            "--sent",
            "absent.csv",
        ],
        &[
            "priority-fees",
            "tests/fixtures/node_hip3",
            "--market",
            "BTC",
            "--market",
            "xyz:GOLD=4",
            "--asset",
            "110003",
            "--replica",
            "tests/fixtures/node_hip3/xyzGOLD_1260580001_1260590000_replica_cmds.jsonl.gz",
        ],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("one market"),
            "{out:?}"
        );
    }
}
