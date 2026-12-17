//! Audit of the node reader (M26), 2026-12-17. Each test states what a
//! correct reader must do; the ones marked `#[ignore]` fail on main today
//! and are filed as issues. Run them with
//! `cargo test --test audit_node_reader -- --include-ignored`.

use std::io::Read;
use std::num::NonZeroU64;

use hl_replay::node::{
    Checkpoint, NodeData, NodeReader, open, read_checkpoint, read_checkpoint_file, verified_replay,
};
use hl_replay::replay::ReplayConfig;
use hl_replay::sim::{SimConfig, Simulator, Tif};
use hl_replay::{Px, Scale, Side, Sz};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const SEED: u64 = 1_260_150_000;
const END: u64 = 1_260_160_000;

fn scale() -> Scale {
    Scale::perp(2)
}

fn checkpoint(h: u64) -> Checkpoint {
    read_checkpoint_file(
        format!("{DIR}/sol_{h}_l4_checkpoint.json.gz"),
        "SOL",
        scale(),
        Some(h),
    )
    .unwrap()
}

fn base() -> String {
    format!("{DIR}/sol_{}_{END}", SEED + 1)
}

fn diffs() -> Box<dyn std::io::BufRead> {
    open(format!("{}_node_raw_book_diffs.jsonl.gz", base())).unwrap()
}

fn read_with_fills(fills: &[u8]) -> NodeData {
    NodeReader::new("SOL", scale())
        .read(diffs(), fills)
        .unwrap()
}

fn fixture_fills() -> String {
    let mut s = String::new();
    open(format!("{}_node_fills.jsonl.gz", base()))
        .unwrap()
        .read_to_string(&mut s)
        .unwrap();
    s
}

/// Baseline: the fixture reconciles and every trade is read as a fill.
#[test]
fn baseline_counts() {
    let d = read_with_fills(fixture_fills().as_bytes());
    println!("baseline {:?}", d.report);
    assert_eq!(d.report.fills, 931);
    assert_eq!(d.report.fills_unmatched, 0);
}

/// Finding: the checkpoint check cannot see the fills file. With no fills
/// at all (a wrong hour, an empty file), every trade becomes a resize, the
/// book still matches the checkpoint exactly, and the replay is reported
/// verified. A simulator on it sees no trades.
#[test]
#[ignore = "fails on main: issue filed"]
fn a_missing_fills_file_fails_verification() {
    let d = read_with_fills(b"");
    println!("no fills {:?}", d.report);
    let r = verified_replay(
        &d,
        &[checkpoint(SEED), checkpoint(END)],
        ReplayConfig::default(),
    );
    assert!(
        r.is_err(),
        "trades read as resizes, yet the replay is verified"
    );
}

/// Finding: one block dropped from the fills (a writer stall, node issue
/// #154) is not detected either: its trades become resizes.
#[test]
#[ignore = "fails on main: issue filed"]
fn a_gap_in_the_fills_file_is_an_error() {
    let fills = fixture_fills();
    let mut dropped = false;
    let kept: Vec<&str> = fills
        .lines()
        .filter(|l| {
            if !dropped && l.contains("\"crossed\":false") {
                dropped = true;
                false
            } else {
                true
            }
        })
        .collect();
    let d = read_with_fills(kept.join("\n").as_bytes());
    println!("one fills block dropped {:?}", d.report);
    let r = verified_replay(
        &d,
        &[checkpoint(SEED), checkpoint(END)],
        ReplayConfig::default(),
    );
    assert!(r.is_err(), "a fills block went missing and nothing noticed");
}

/// Finding: "verified" with nothing verified. One checkpoint returns Ok
/// with `checkpoints_checked` 0.
#[test]
#[ignore = "fails on main: issue filed"]
fn verified_replay_with_no_later_checkpoint_is_not_verified() {
    let d = read_with_fills(fixture_fills().as_bytes());
    let r = verified_replay(&d, &[checkpoint(SEED)], ReplayConfig::default());
    assert!(r.is_err(), "Ok with checkpoints_checked = 0");
}

/// Finding: diffs that do not reach the seed's block read as an empty
/// window, and verify.
#[test]
#[ignore = "fails on main: issue filed"]
fn diffs_that_end_before_the_seed_are_an_error() {
    let d = NodeReader::new("SOL", scale())
        .blocks(Some(END + 5_001), None)
        .read(diffs(), fixture_fills().as_bytes())
        .unwrap();
    assert_eq!(d.blocks, None);
    let mut seed = checkpoint(END);
    seed.height = END + 5_000;
    let r = verified_replay(&d, &[seed, checkpoint(END)], ReplayConfig::default());
    assert!(r.is_err(), "no data read, yet verified");
}

// A synthetic market: bid 10.00, ask 12.00, a filler add every block.
const CK: &str = r#"[["SOL",[[
  {"coin":"SOL","side":"B","limitPx":"10.0","sz":"1.0","oid":1,"isTrigger":false,"tif":"Alo"}],[
  {"coin":"SOL","side":"A","limitPx":"12.0","sz":"1.0","oid":2,"isTrigger":false,"tif":"Alo"}]]]]"#;

fn line(b: u64, ms: u64, events: &str) -> String {
    format!(
        r#"{{"local_time":"x","block_time":"2026-12-16T00:00:{:02}.{:03}","block_number":{b},"events":[{events}]}}"#,
        ms / 1000,
        ms % 1000
    )
}

fn filler(b: u64) -> String {
    format!(
        r#"{{"user":"u","oid":{},"coin":"SOL","side":"B","px":"9.0","raw_book_diff":{{"new":{{"sz":"1.0"}}}}}}"#,
        1000 + b
    )
}

/// Submit an ALO bid at 11.00 after block 101 (it rests in 102); in block
/// 103 a real post-only ask is placed at 11.00, valid in history (best bid
/// 10.00). Returns how much our bid filled.
fn alo_ask_at_our_price(statuses: Option<&str>) -> Sz {
    let diffs = [
        line(101, 1000, &filler(101)),
        line(102, 1100, &filler(102)),
        line(
            103,
            1200,
            r#"{"user":"m","oid":50,"coin":"SOL","side":"A","px":"11.0","raw_book_diff":{"new":{"sz":"5.0"}}}"#,
        ),
        line(104, 1300, &filler(104)),
    ];
    let mut r = NodeReader::new("SOL", scale());
    if let Some(s) = statuses {
        r = r.statuses(s.as_bytes()).unwrap();
    }
    let d = r.read(diffs.join("\n").as_bytes(), &b""[..]).unwrap();
    let seed = read_checkpoint(CK.as_bytes(), "SOL", scale(), Some(100)).unwrap();
    let (w, _) = verified_replay(&d, &[seed], ReplayConfig::default()).unwrap();
    let cfg = SimConfig {
        latency: NonZeroU64::new(1).unwrap(),
        ..SimConfig::default()
    };
    let mut s = Simulator::verified(w, cfg);
    s.step().unwrap().unwrap();
    let id = s.submit(Side::Bid, Px(110_000), Sz(100), Tif::Alo);
    while let Some(b) = s.step() {
        b.unwrap();
    }
    println!("{:?}", s.order(id));
    s.order(id).filled
}

/// Control: with order statuses the ask is known to be post-only and
/// fills nothing.
#[test]
fn with_statuses_a_post_only_ask_does_not_fill_us() {
    let st = line(
        103,
        1200,
        r#"["m",{"status":"open","order":{"coin":"SOL","oid":50,"tif":"Alo"}}]"#,
    );
    assert_eq!(alo_ask_at_our_price(Some(&st)), Sz(0));
}

/// Finding: without statuses (the bundled fixture and the README path)
/// every add the reader cannot place is guessed GTC, so a post-only ask at
/// our price "trades" with our bid. Hyperliquid would have rejected that
/// ask; it never fills us.
#[test]
#[ignore = "fails on main: issue filed"]
fn without_statuses_a_post_only_ask_does_not_fill_us() {
    assert_eq!(alo_ask_at_our_price(None), Sz(0));
}
