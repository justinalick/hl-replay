//! M32: `hyperghost export hftbacktest` on the node fixture laid out as a
//! node writes it, and on the Oxford hour.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use hyperghost::hftbacktest::{self, ExportReport};
use hyperghost::replay::ReplayConfig;
use hyperghost::snapshot::{At, book_at, write_l4};
use hyperghost::source::{Market, NodeDir, Source, Window};

const NODE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const OX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/oxford");
const SEED: u64 = 1_260_150_000;
const END: u64 = 1_260_160_000;

fn tmp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("hyperghost-export-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// The fixture as a node writes it: one hourly file per stream, and a
/// checkpoint directory.
fn node_dir(root: &Path) -> (PathBuf, PathBuf) {
    for (kind, stream) in [
        ("raw_book_diffs", "node_raw_book_diffs_by_block"),
        ("fills", "node_fills_by_block"),
    ] {
        let mut text = String::new();
        hyperghost::node::open(format!(
            "{NODE}/sol_{}_{END}_node_{kind}.jsonl.gz",
            SEED + 1
        ))
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
        let day = root
            .join("data")
            .join(stream)
            .join("hourly")
            .join("20261216");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::File::create(day.join("19"))
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }
    let cks = root.join("checkpoints");
    std::fs::create_dir_all(&cks).unwrap();
    for h in [SEED, END] {
        let name = format!("sol_{h}_l4_checkpoint.json.gz");
        std::fs::copy(Path::new(NODE).join(&name), cks.join(&name)).unwrap();
    }
    (root.join("data"), cks)
}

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

fn read(p: &Path) -> Vec<hftbacktest::HbtEvent> {
    hftbacktest::read_npy(&std::fs::read(p).unwrap()).unwrap()
}

/// The command's file equals the library's conversion of the verified
/// replay, and its JSON report the library's report. Split at a middle
/// checkpoint, the range is read in two windows and gives the same file.
#[test]
fn node_export_matches_the_library_in_one_window_or_two() {
    let root = tmp("node");
    let (data, cks) = node_dir(&root);
    let sol = Market::perp("SOL", 2);
    let dir = NodeDir::new(&data, &cks);
    let loaded = dir.load(&sol, Window::default()).unwrap();
    let (want, want_report) = hftbacktest::export(
        loaded.verify(ReplayConfig::default()).unwrap(),
        sol.scale,
        0,
    )
    .unwrap();

    let out = root.join("out");
    let (d, c, o) = (
        data.to_str().unwrap(),
        cks.to_str().unwrap(),
        out.to_str().unwrap(),
    );
    let args = [
        "export",
        "hftbacktest",
        d,
        "--checkpoints",
        c,
        "--market",
        "SOL=2",
        "--out",
        o,
        "--json",
    ];
    let (code, stdout, stderr) = run(&args);
    assert_eq!(code, 0, "{stderr}");
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(json[0]["coin"], "SOL");
    let report: ExportReport = serde_json::from_value(json[0]["report"].clone()).unwrap();
    assert_eq!(report, want_report);
    assert_eq!(read(&out.join("SOL.npy")), want);

    // A middle checkpoint, written from the verified rebuild, splits the
    // range: two windows, each verified, and the same file.
    let mid = SEED + 5_000;
    let (book, _) = book_at(
        loaded.verify(ReplayConfig::default()).unwrap(),
        At::Block(mid),
    )
    .unwrap();
    let mut f = std::fs::File::create(cks.join(format!("sol_{mid}_l4.json"))).unwrap();
    write_l4(&mut f, &book, "SOL", sol.scale).unwrap();
    drop(f);
    assert_eq!(dir.segments(Window::default()).unwrap().len(), 2);
    let (code, stdout, stderr) = run(&args[..args.len() - 1]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.contains("16451 adds were placed in front"),
        "{stdout}"
    );
    assert_eq!(read(&out.join("SOL.npy")), want);

    let mut audited = args.to_vec();
    audited.push("--audit");
    let (code, stdout, stderr) = run(&audited);
    assert_eq!(code, 0, "{stderr}");
    let audited: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(audited[0]["report"], json[0]["report"]);
    assert!(json[0].get("audit").is_none());
    let bounds = &audited[0]["audit"];
    let source = loaded
        .verify(ReplayConfig::default())
        .unwrap()
        .into_replay();
    let first = source.events().first().unwrap();
    let last = source.events().last().unwrap();
    assert_eq!(
        bounds["event_blocks"],
        serde_json::json!([first.block, last.block])
    );
    assert_eq!(
        bounds["event_times_ns"],
        serde_json::json!([first.ts_ns, last.ts_ns])
    );
    assert_eq!(bounds["windows"], 2);
    assert_eq!(bounds["feed_latency_ns"], 0);
    let times = serde_json::json!([want[0].exch_ts, want.last().unwrap().exch_ts]);
    assert_eq!(bounds["exchange_times_ns"], times);
    assert_eq!(bounds["local_times_ns"], times);
    assert_eq!(read(&out.join("SOL.npy")), want);

    // A window with no checkpoint after its seed verifies nothing: refused,
    // and no file is left behind.
    std::fs::remove_file(out.join("SOL.npy")).unwrap();
    let to = (SEED + 4_000).to_string();
    let mut short = args.to_vec();
    short.extend(["--to", &to]);
    let (code, _, stderr) = run(&short);
    assert_eq!(code, 1);
    assert!(stderr.contains("fewer than two checkpoints"), "{stderr}");
    assert!(!out.join("SOL.npy").exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn oxford_export_matches_the_library() {
    let out = tmp("oxford");
    let f = |k: &str| format!("{OX}/btc_20251201_00_{k}");
    let (diffs, statuses, trades) = (
        f("book_diffs.jsonl.gz"),
        f("order_statuses.bin.gz"),
        f("trades.jsonl.gz"),
    );
    let (code, stdout, stderr) = run(&[
        "export",
        "hftbacktest",
        "--oxford",
        &diffs,
        &statuses,
        &trades,
        "--market",
        "BTC=5",
        "--out",
        out.to_str().unwrap(),
        "--feed-latency-ns",
        "1000000",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.starts_with("BTC: "), "{stdout}");
    assert!(
        !stdout.contains("insertBefore"),
        "Oxford data has no priority placements"
    );

    let (code, stdout, stderr) = run(&[
        "export",
        "hftbacktest",
        "--oxford",
        &diffs,
        &statuses,
        &trades,
        "--market",
        "BTC=5",
        "--out",
        out.to_str().unwrap(),
        "--feed-latency-ns",
        "1000000",
        "--json",
        "--audit",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let rows: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let audit = &rows[0]["audit"];
    assert_eq!(audit["event_blocks"], serde_json::Value::Null);
    assert_eq!(audit["windows"], 1);
    assert_eq!(audit["feed_latency_ns"], 1_000_000);
    let src = hyperghost::source::OxfordFiles {
        diffs: diffs.into(),
        statuses: statuses.into(),
        trades: trades.into(),
    };
    let btc = Market::perp("BTC", 5);
    let loaded = src.load(&btc, Window::default()).unwrap();
    let (want, _) = hftbacktest::export(
        loaded.verify(ReplayConfig::default()).unwrap(),
        btc.scale,
        1_000_000,
    )
    .unwrap();
    let got = read(&out.join("BTC.npy"));
    assert_eq!(got, want);
    assert!(got.iter().all(|e| e.local_ts == e.exch_ts + 1_000_000));
    assert_eq!(
        audit["local_times_ns"],
        serde_json::json!([got[0].local_ts, got.last().unwrap().local_ts])
    );
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn export_usage_errors_exit_2() {
    for (args, msg) in [
        (&["export"][..], "needs a format"),
        (
            &[
                "export",
                "hftbacktest",
                "d",
                "--market",
                "BTC",
                "--feed-latency-ns",
                "-1",
            ][..],
            "nonnegative",
        ),
        (
            &[
                "export",
                "hftbacktest",
                "d",
                "--market",
                "BTC",
                "--feed-latency-ns",
                "9223372036854775807",
            ][..],
            "i64::MAX",
        ),
        (
            &["export", "hftbacktest", "d", "--market", "BTC", "--audit"][..],
            "requires --json",
        ),
        (&["export", "parquet"][..], "unknown export format"),
        (&["export", "hftbacktest", "d"][..], "at least one --market"),
        (
            &["export", "hftbacktest", "d", "--market", "ZZZ"][..],
            "szDecimals not known",
        ),
        (
            &["export", "hftbacktest", "d", "--market", "SOL=7"][..],
            "0 to 6",
        ),
        (
            &["export", "hftbacktest", "--market", "SOL=2"][..],
            "node data directory or --oxford",
        ),
    ] {
        let (code, _, stderr) = run(args);
        assert_eq!(code, 2, "{args:?}");
        assert!(stderr.contains(msg), "{args:?}: {stderr}");
    }
}

/// Without `--checkpoints`, checkpoints are read from the data directory
/// (the flat fixture keeps them there).
#[test]
fn export_reads_checkpoints_from_the_data_dir_by_default() {
    let out = tmp("default-ck");
    let o = out.to_str().unwrap();
    let (code, _, stderr) = run(&[
        "export",
        "hftbacktest",
        NODE,
        "--market",
        "SOL=2",
        "--out",
        o,
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(out.join("SOL.npy").is_file());
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn missing_input_preserves_an_existing_feed() {
    let out = tmp("missing");
    let feed = out.join("SOL.npy");
    std::fs::write(&feed, b"existing feed").unwrap();
    let (code, _, stderr) = run(&[
        "export",
        "hftbacktest",
        out.join("missing").to_str().unwrap(),
        "--market",
        "SOL=2",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(std::fs::read(feed).unwrap(), b"existing feed");
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
    std::fs::remove_dir_all(out).unwrap();
}

#[test]
fn two_verified_markets_cannot_share_a_sanitized_file_name() {
    let root = tmp("collision");
    let out = root.join("out");
    std::fs::create_dir(&out).unwrap();
    let feed = out.join("xyz_GOLD.npy");
    std::fs::write(&feed, b"existing feed").unwrap();
    let line =
        r#"{"local_time":"x","block_number":101,"block_time":"2026-12-16T00:00:00.1","events":[]}"#;
    for stream in ["node_raw_book_diffs", "node_fills"] {
        std::fs::write(root.join(format!("{stream}.jsonl")), line).unwrap();
    }
    for height in [100, 101] {
        std::fs::write(
            root.join(format!("{height:06}.json")),
            r#"[["xyz:GOLD",[[],[]]],["xyz_GOLD",[[],[]]]]"#,
        )
        .unwrap();
    }
    let (code, _, stderr) = run(&[
        "export",
        "hftbacktest",
        root.to_str().unwrap(),
        "--market",
        "xyz:GOLD=4",
        "--market",
        "xyz_GOLD=4",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_ne!(code, 0, "colliding feeds were published");
    assert!(stderr.contains("xyz_GOLD.npy"), "{stderr}");
    assert_eq!(std::fs::read(feed).unwrap(), b"existing feed");
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
    std::fs::remove_dir_all(root).unwrap();
}
