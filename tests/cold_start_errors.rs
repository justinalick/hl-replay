//! Error messages a stranger hit in the 0.10.1 cold-start test.

use std::process::Command;

const NODE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");

fn own_orders(users: &[&str]) -> (i32, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_hyperghost"));
    c.args(["own-orders", NODE, "--market", "SOL"]);
    for u in users {
        c.args(["--user", u]);
    }
    let o = c.output().expect("run hyperghost");
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// A malformed address finds no orders; the error counts it and prints no
/// address, malformed or not.
#[test]
fn own_orders_counts_malformed_addresses_and_prints_none() {
    let absent = "0x00000000000000000000000000000000000abcde";
    let (code, out, err) = own_orders(&["0xdeadbeef", "nonsense", absent]);
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("2 of the 3 given addresses are not 0x followed by 40 hex digits"),
        "{err}"
    );
    for leaked in ["deadbeef", "nonsense", "abcde"] {
        assert!(!err.contains(leaked) && !out.contains(leaked), "{err}{out}");
    }
}

/// A well-formed address with no orders gets no such hint.
#[test]
fn own_orders_gives_no_hint_for_a_well_formed_address() {
    let (code, _, err) = own_orders(&["0x00000000000000000000000000000000000abcde"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("no SOL orders found"), "{err}");
    assert!(!err.contains("40 hex digits"), "{err}");
}
