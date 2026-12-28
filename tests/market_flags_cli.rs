//! One spelling for a market in every command (issue 69): `--market
//! COIN=N`, or `--market COIN` with `--markets <dir>`; the older
//! spellings (`--coins`/`--sz-decimals`/`--info` for extract, `--coin`/
//! `--sz-decimals` for own-orders) still work and give the same result.

use std::path::PathBuf;
use std::process::Command;

const GOLD: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node_hip3");
const MARKETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/markets");
const USER: &str = "0x0000000000000000000000000000000000000001";

fn run(args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .args(args)
        .output()
        .unwrap();
    (
        o.status.code().unwrap(),
        String::from_utf8(o.stdout).unwrap(),
        String::from_utf8(o.stderr).unwrap(),
    )
}

fn tmp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("hyperghost-mkt-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    p
}

#[test]
fn extract_takes_market_and_the_old_spellings() {
    let spellings: [&[&str]; 4] = [
        &["--market", "xyz:GOLD=4"],
        &["--market", "xyz:GOLD", "--markets", MARKETS],
        &["--coins", "xyz:GOLD", "--sz-decimals", "xyz:GOLD=4"],
        &["--coins", "xyz:GOLD", "--info", MARKETS],
    ];
    for (i, flags) in spellings.iter().enumerate() {
        let out = tmp(&format!("extract{i}"));
        let mut args = vec!["extract", GOLD, "--out", out.to_str().unwrap()];
        args.extend_from_slice(flags);
        let (code, stdout, stderr) = run(&args);
        assert_eq!(code, 0, "{flags:?}: {stderr}");
        assert!(
            stdout.contains("verified xyz:GOLD: 30590 events"),
            "{flags:?}: {stdout}"
        );
        let _ = std::fs::remove_dir_all(&out);
    }
    let (code, _, stderr) = run(&["extract", GOLD, "--market", "xyz:GOLD", "--out", "x"]);
    assert_eq!(code, 2);
    assert!(stderr.contains("--market COIN=szDecimals"), "{stderr}");
}

#[test]
fn own_orders_takes_market_and_the_old_spelling() {
    let spellings: [&[&str]; 3] = [
        &["--market", "xyz:GOLD=4"],
        &["--market", "xyz:GOLD", "--markets", MARKETS],
        &["--coin", "xyz:GOLD", "--sz-decimals", "4"],
    ];
    let mut outs = Vec::new();
    for flags in spellings {
        let mut args = vec!["own-orders", GOLD, "--user", USER];
        args.extend_from_slice(flags);
        let (code, stdout, stderr) = run(&args);
        assert_eq!(code, 0, "{flags:?}: {stderr}");
        outs.push(stdout);
    }
    assert!(outs.iter().all(|o| *o == outs[0]));
    let (code, _, stderr) = run(&[
        "own-orders",
        GOLD,
        "--coin",
        "SOL",
        "--market",
        "xyz:GOLD=4",
        "--user",
        USER,
    ]);
    assert_eq!(code, 2);
    assert!(stderr.contains("different coins"), "{stderr}");
}

#[test]
fn export_and_live_take_markets_dir() {
    let (a, b) = (tmp("exp-a"), tmp("exp-b"));
    for (out, flags) in [
        (&a, &["--market", "xyz:GOLD=4"][..]),
        (&b, &["--market", "xyz:GOLD", "--markets", MARKETS][..]),
    ] {
        let mut args = vec![
            "export",
            "hftbacktest",
            GOLD,
            "--out",
            out.to_str().unwrap(),
        ];
        args.extend_from_slice(flags);
        let (code, _, stderr) = run(&args);
        assert_eq!(code, 0, "{flags:?}: {stderr}");
    }
    assert_eq!(
        std::fs::read(a.join("xyz_GOLD.npy")).unwrap(),
        std::fs::read(b.join("xyz_GOLD.npy")).unwrap()
    );
    let _ = (std::fs::remove_dir_all(&a), std::fs::remove_dir_all(&b));
    // live resolves --market the same way before it starts.
    let (code, _, stderr) = run(&["live", GOLD, "--checkpoints", GOLD, "--market", "xyz:GOLD"]);
    assert_eq!(code, 2);
    assert!(stderr.contains("szDecimals not known"), "{stderr}");
}

/// `live DIR ... --info-server` with the address forgotten ran without an
/// info server and said nothing, so it never asked for a checkpoint; with
/// another option behind it, that option was taken for the address. The same
/// went for `--markets`. `serve` reads these options with `live`.
#[test]
fn live_refuses_an_option_whose_value_is_missing() {
    let dir = tmp("live_no_value");
    let d = dir.to_str().unwrap();
    let start = [
        "live",
        d,
        "--checkpoints",
        d,
        "--market",
        "SOL=2",
        "--for",
        "0",
    ];
    for (option, needs) in [
        ("--info-server", "--info-server needs host:port"),
        ("--markets", "--markets needs a directory"),
        ("--checkpoints", "--checkpoints needs a directory"),
        ("--metrics", "--metrics needs addr:port"),
    ] {
        for rest in [&[option][..], &[option, "--json"]] {
            let (code, out, err) = run(&[&start[..], rest].concat());
            assert_eq!(code, 2, "{rest:?}: {out}{err}");
            assert!(err.contains(needs), "{rest:?}: {err}");
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}
