//! Replays the committed Oxford fixture with full reconciliation (DESIGN.md
//! section 6, levels 1 and 2). Any violation fails with a readable message.

use std::path::Path;

use hl_replay::oxford::{self, diff::parse_diffs};
use hl_replay::reconcile::replay_oxford;
use hl_replay::{EventKind, Scale};

const DIR: &str = "tests/fixtures/oxford";

fn load() -> (Vec<oxford::RawDiff>, Vec<oxford::StatusRecord>) {
    let scale = Scale::for_coin("BTC").unwrap();
    let diffs =
        oxford::read_gz(&Path::new(DIR).join("btc_20251201_00_book_diffs.jsonl.gz")).unwrap();
    let stats =
        oxford::read_gz(&Path::new(DIR).join("btc_20251201_00_order_statuses.bin.gz")).unwrap();
    (
        parse_diffs(&diffs, "BTC", scale).unwrap(),
        oxford::parse_statuses(&stats).unwrap(),
    )
}

fn load_trades() -> Vec<oxford::Trade> {
    let scale = Scale::for_coin("BTC").unwrap();
    let text = oxford::read_gz(&Path::new(DIR).join("btc_20251201_00_trades.jsonl.gz")).unwrap();
    oxford::parse_trades(&text, "BTC", scale).unwrap()
}

#[test]
fn fixture_counts_match_manifest() {
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(Path::new(DIR).join("btc_20251201_00_manifest.json")).unwrap(),
    )
    .unwrap();
    let (diffs, statuses) = load();
    assert_eq!(
        diffs.len() as u64,
        manifest["book_diffs"]["records"].as_u64().unwrap()
    );
    assert_eq!(
        statuses.len() as u64,
        manifest["order_statuses"]["records"].as_u64().unwrap()
    );
    let trades = load_trades();
    assert_eq!(
        trades.len() as u64,
        manifest["trades"]["records"].as_u64().unwrap()
    );
    assert_eq!(
        trades.iter().filter(|t| t.taker_twap).count() as u64,
        manifest["trades"]["records_with_twap_id"].as_u64().unwrap()
    );
}

#[test]
fn fixture_reconciles() {
    let scale = Scale::for_coin("BTC").unwrap();
    let (diffs, statuses) = load();
    let joined = oxford::join(&diffs, &statuses, scale);
    let (book, report) = replay_oxford(&joined, &statuses, scale).unwrap_or_else(|v| panic!("{v}"));
    println!("{report:#?}");
    assert_eq!(report.events, diffs.len());
    assert_eq!(
        report.seeds, 1982,
        "seed count documented in ATTRIBUTION.md and DESIGN.md"
    );
    assert!(book.best_bid() < book.best_ask());
}

#[test]
fn oids_increase_in_execution_order() {
    // DESIGN.md D5: open oids strictly increase; only triggered orders
    // (which keep their original oid) may add out of order.
    let (diffs, statuses) = load();
    let opens: Vec<u64> = statuses
        .iter()
        .filter(|r| r.status_id == oxford::status::status_id::OPEN)
        .map(|r| r.oid)
        .collect();
    assert!(opens.windows(2).all(|w| w[0] < w[1]));
    let triggered: std::collections::HashSet<u64> = statuses
        .iter()
        .filter(|r| r.status_id == oxford::status::status_id::TRIGGERED)
        .map(|r| r.oid)
        .collect();
    let scale = Scale::for_coin("BTC").unwrap();
    let joined = oxford::join(&diffs, &statuses, scale);
    let mut last = 0;
    for e in &joined.events {
        if let EventKind::Add { .. } = e.kind {
            assert!(
                e.oid > last || triggered.contains(&e.oid),
                "oid {} after {last} at event {}",
                e.oid,
                e.seq
            );
            last = last.max(e.oid);
        }
    }
}

#[test]
fn corrupted_fixture_fails_readably() {
    // Drop one remove. The stale order then crosses the book, collides with a
    // later event, or outlives its terminal status. The run must fail.
    let scale = Scale::for_coin("BTC").unwrap();
    let (mut diffs, statuses) = load();
    let i = diffs
        .iter()
        .position(|d| d.kind == oxford::DiffKind::Remove && d.oid > 253_900_100_000)
        .unwrap();
    let oid = diffs.remove(i).oid;
    let joined = oxford::join(&diffs, &statuses, scale);
    let err = replay_oxford(&joined, &statuses, scale).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("reconciliation failed"), "{msg}");
    println!("{msg} (dropped oid {oid})");
}
