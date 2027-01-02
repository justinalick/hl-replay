//! A later taker payment must not affect which GTC twins get compared.
#![cfg(feature = "cli")]

use serde_json::{Value, json};
use std::io::Write;

fn report(tied: bool, paid: &[u64]) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let ask = json!({"coin":"SOL","oid":4,"side":"A","limitPx":"100","sz":"1"});
    for (name, value) in [
        (
            "000000.json",
            json!({"height":0,"books":[["SOL",[[],[ask]]]]}),
        ),
        (
            "000002.json",
            json!({"height":2,"books":[["SOL",[[{"coin":"SOL","oid":8,"side":"B","limitPx":"99","sz":"1"}],[]]]]}),
        ),
    ] {
        std::fs::write(path.join(name), value.to_string()).unwrap();
    }
    let mut diffs = std::fs::File::create(path.join("node_raw_book_diffs.jsonl")).unwrap();
    let mut fills = std::fs::File::create(path.join("node_fills.jsonl")).unwrap();
    let mut statuses = std::fs::File::create(path.join("node_order_statuses.jsonl")).unwrap();
    for (h, oid, side, other) in [(1, 4, "A", "B"), (2, 7, "B", "A")] {
        let sec = if tied { 0 } else { h };
        let time = format!("2026-12-16T00:00:0{sec}.0");
        let line = |events: Value| json!({"block_number":h,"block_time":time,"events":events});
        let mut changes = vec![
            json!({"coin":"SOL","oid":oid,"side":side,"px":"100",
                   "raw_book_diff":{"update":{"origSz":"1","newSz":"0"}}}),
            json!({"coin":"SOL","oid":oid,"side":side,"px":"100","raw_book_diff":"remove"}),
        ];
        let mut opens = vec![];
        if h == 1 {
            // Keep one ALO order to score even when the GTC is excluded.
            changes.insert(
                0,
                json!({"coin":"SOL","oid":8,"side":"B","px":"99",
                                "raw_book_diff":{"new":{"sz":"1"}}}),
            );
            opens.push(json!({"status":"open","order":{"coin":"SOL","oid":8,"tif":"Alo"}}));
            // The historical taker clears the ask before our bid rests.
            // Our GTC twin crosses it unless that taker paid for priority.
            changes.push(json!({"coin":"SOL","oid":7,"side":"B","px":"100",
                                "raw_book_diff":{"new":{"sz":"1"}}}));
            opens.push(json!({"status":"open","order":{"coin":"SOL","oid":7,"tif":"Gtc"}}));
        }
        let maker = json!({"coin":"SOL","oid":oid,"side":side,"px":"100",
                           "sz":"1","time":h,"tid":h,"crossed":false});
        let mut taker = maker.clone();
        taker["oid"] = json!(10 + h);
        taker["side"] = json!(other);
        taker["crossed"] = json!(true);
        if paid.contains(&h) {
            taker["priorityGas"] = json!("0.5");
        }
        writeln!(diffs, "{}", line(json!(changes))).unwrap();
        writeln!(fills, "{}", line(json!([["v", maker], ["u", taker]]))).unwrap();
        writeln!(statuses, "{}", line(json!(opens))).unwrap();
    }
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .current_dir(path)
        .args(["holdout", ".", "SOL", "2"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice::<Value>(&out.stdout).unwrap()["by_tif"]["gtc"].clone()
}

#[test]
fn later_fee_cannot_prevent_an_earlier_cross() {
    let result = report(true, &[2]);
    assert_eq!(result["excluded_crossing"], 1);
    assert_eq!(result["scored"], 0);
}

#[test]
fn only_the_arrival_height_matters() {
    for tied in [false, true] {
        for paid in [&[1][..], &[1, 2], &[]] {
            let result = report(tied, paid);
            assert_eq!(result["scored"], u64::from(paid.contains(&1)));
        }
    }
    assert_eq!(report(false, &[2])["scored"], 0);
}
