//! Replays the committed Oxford fixture with full reconciliation (DESIGN.md
//! section 6, levels 1 and 2). Any violation fails with a readable message.

use std::path::Path;

use hl_replay::oxford::{self, status::status_id};
use hl_replay::reconcile::replay_oxford;
use hl_replay::{EventKind, Sz};

#[allow(missing_docs, dead_code)]
mod common;

#[test]
fn fixture_counts_match_manifest() {
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(Path::new(common::DIR).join("btc_20251201_00_manifest.json")).unwrap(),
    )
    .unwrap();
    let f = common::load();
    let count = |key: &str, field: &str| manifest[key][field].as_u64().unwrap();
    assert_eq!(f.diffs.len() as u64, count("book_diffs", "records"));
    assert_eq!(f.statuses.len() as u64, count("order_statuses", "records"));
    assert_eq!(f.trades.len() as u64, count("trades", "records"));
    assert_eq!(
        f.trades.iter().filter(|t| t.taker_twap).count() as u64,
        count("trades", "records_with_twap_id")
    );
}

#[test]
fn fixture_reconciles() {
    let f = common::load();
    let joined = f.join();
    let (book, report) =
        replay_oxford(&joined, &f.statuses, f.scale).unwrap_or_else(|v| panic!("{v}"));
    println!("{report:#?}");
    assert_eq!(report.events, f.diffs.len());
    assert_eq!(
        report.seeds, 1982,
        "seed count documented in ATTRIBUTION.md and DESIGN.md"
    );
    // Every update diff is a trade from the trade file or a reduce-only clip.
    assert_eq!(
        (report.fills, report.resizes, report.resizes_unverified),
        (3253, 9, 0)
    );
    assert_eq!(report.fills, f.trades.len());
    assert!(book.best_bid() < book.best_ask());
}

/// Audit finding 2: v0.1.1 gave a fill the previous diff's time unless the
/// order had a partial-fill status, so a fill that opened its block was
/// stamped one block early (218 of the 3,253 fills here). Every fill now
/// carries the block time of its trade.
#[test]
fn fills_carry_their_trade_time() {
    let f = common::load();
    let joined = f.reconciled();
    let fills: Vec<_> = joined
        .events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::Fill { before, after } => Some((e, Sz(before.0 - after.0))),
            _ => None,
        })
        .collect();
    assert_eq!(fills.len(), f.trades.len());
    assert_eq!(joined.trades, f.trades);
    for ((e, sz), t) in fills.iter().zip(&f.trades) {
        assert_eq!(
            (e.oid, e.side, e.px, *sz, e.ts_ns),
            (t.maker_oid, t.maker_side, t.px, t.sz, t.ts_ns),
            "event {}",
            e.seq
        );
    }
    // A fill to zero is removed in the block that filled it.
    let mut emptied = std::collections::HashMap::new();
    for e in &joined.events {
        match e.kind {
            EventKind::Fill { after: Sz(0), .. } => {
                emptied.insert(e.oid, e.ts_ns);
            }
            EventKind::Remove { .. } => {
                if let Some(ts) = emptied.remove(&e.oid) {
                    assert_eq!(ts, e.ts_ns, "oid {} rests empty across a block", e.oid);
                }
            }
            _ => {}
        }
    }
    assert!(emptied.is_empty());
}

#[test]
fn oids_increase_in_execution_order() {
    // DESIGN.md D5: open oids strictly increase; only triggered orders
    // (which keep their original oid) may add out of order.
    let f = common::load();
    let opens: Vec<u64> = f
        .statuses
        .iter()
        .filter(|r| r.status_id == status_id::OPEN)
        .map(|r| r.oid)
        .collect();
    assert!(opens.windows(2).all(|w| w[0] < w[1]));
    let triggered: std::collections::HashSet<u64> = f
        .statuses
        .iter()
        .filter(|r| r.status_id == status_id::TRIGGERED)
        .map(|r| r.oid)
        .collect();
    let mut last = 0;
    for e in &f.join().events {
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
    let mut f = common::load();
    let i = f
        .diffs
        .iter()
        .position(|d| d.kind == oxford::DiffKind::Remove && d.oid > 253_900_100_000)
        .unwrap();
    let oid = f.diffs.remove(i).oid;
    let err = replay_oxford(&f.join(), &f.statuses, f.scale).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("reconciliation failed"), "{msg}");
    println!("{msg} (dropped oid {oid})");
}

/// The trade file is ground truth for fills: a trade missing from it, a
/// trade with another size, or a fill missing from the diffs fails the run.
#[test]
fn a_dropped_or_resized_trade_fails() {
    let f = common::load();
    let reduce_only: std::collections::HashSet<u64> = f
        .statuses
        .iter()
        .filter(|r| r.reduce_only)
        .map(|r| r.oid)
        .collect();
    // An order that is not reduce-only and trades exactly once, so no later
    // fill of the same order can stand in for the one that is removed.
    let trades_of = |oid| f.trades.iter().filter(|t| t.maker_oid == oid).count();
    let i = (1000..f.trades.len())
        .find(|&i| {
            let oid = f.trades[i].maker_oid;
            !reduce_only.contains(&oid) && trades_of(oid) == 1
        })
        .unwrap();
    let oid = f.trades[i].maker_oid;
    let check = |diffs: &[oxford::RawDiff], trades: &[oxford::Trade]| {
        let joined = oxford::join(diffs, &f.statuses, trades, f.scale);
        let err = replay_oxford(&joined, &f.statuses, f.scale).unwrap_err();
        println!("{err}");
        (err.check, err.oid)
    };

    let mut dropped = f.trades.clone();
    dropped.remove(i);
    assert_eq!(
        check(&f.diffs, &dropped),
        (
            "size cut without a trade is on a reduce-only order",
            Some(oid)
        )
    );

    let mut resized = f.trades.clone();
    resized[i].sz.0 += 1;
    assert_eq!(
        check(&f.diffs, &resized),
        ("every trade has a fill", Some(oid))
    );

    let mut diffs = f.diffs.clone();
    let update = diffs
        .iter()
        .position(|d| matches!(d.kind, oxford::DiffKind::Update { .. }) && d.oid == oid)
        .unwrap();
    diffs.remove(update);
    assert_eq!(
        check(&diffs, &f.trades),
        ("every trade has a fill", Some(oid))
    );
}
