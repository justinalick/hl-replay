//! Order latency cannot join a send log to multiple lifetimes of one ID.
use hyperghost::{
    live::demo::local_time,
    order_latency::{LatencyConfig, LogRow, measure, reason, scan},
};
use serde_json::json;
use std::{collections::HashSet, fmt::Write as _, io::Cursor};

const T: u64 = 1_797_448_590_000_000_000;
const STEP: u64 = 100_000_000;

#[test]
fn cancel_samples_exclude_both_observed_and_seeded_reuse() {
    let add = |oid| json!({"coin":"SOL","oid":oid,"raw_book_diff":{"new":{"sz":"1"}}});
    let remove = |oid| json!({"coin":"SOL","oid":oid,"raw_book_diff":"remove"});
    // ID 1 was added twice, ID 2 first rested before the recording.
    // ID 3 has one ordinary lifetime and ID 4 only a seeded removal.
    let mut diffs = String::new();
    let mut fills = String::new();
    for (i, events) in [
        vec![],
        vec![add(1), add(3)],
        vec![
            remove(1),
            remove(2),
            remove(3),
            remove(4),
            // Remove then add identifies reuse. Add then remove is one lifetime.
            remove(5),
            add(5),
            add(6),
            remove(6),
        ],
        vec![add(1), add(2)],
        vec![remove(1), remove(2)],
    ]
    .into_iter()
    .enumerate()
    {
        let stamp = local_time(T + u64::try_from(i).unwrap() * STEP);
        writeln!(
            diffs,
            "{}",
            json!({"block_number":i,"block_time":stamp,"events":events})
        )
        .unwrap();
        writeln!(
            fills,
            "{}",
            json!({"block_number":i,"block_time":stamp,"events":[]})
        )
        .unwrap();
    }
    let ids = [1, 2, 3, 4, 5, 6];
    let data = scan(
        diffs.as_bytes(),
        Some(Box::new(Cursor::new(fills))),
        "SOL",
        &HashSet::from(ids),
    )
    .unwrap();
    let log = ids.map(|oid| LogRow {
        oid,
        sent_ns: T,
        cancel_sent_ns: Some(T + STEP),
        ..LogRow::default()
    });
    let report = measure(&data, &log, LatencyConfig::default());
    let cancels: Vec<_> = report
        .orders
        .iter()
        .filter(|row| row.kind == "cancel")
        .map(|row| (row.oid, row.replay_blocks))
        .collect();
    assert_eq!(cancels, [(3, 1), (4, 1), (6, 1)]);
    assert_eq!(report.cancel.excluded[reason::ADDED_TWICE], 3);
    assert_eq!(report.place.excluded[reason::ADDED_TWICE], 3);
    assert_eq!(report.place.measured, 2);
    assert_eq!(report.by_action["cancel"].measured, 3);

    let no_fills = scan(diffs.as_bytes(), None, "SOL", &HashSet::from(ids)).unwrap();
    let report = measure(&no_fills, &log, LatencyConfig::default());
    assert_eq!(report.cancel.excluded[reason::CANCEL_NO_FILLS], ids.len());
}
