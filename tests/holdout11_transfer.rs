//! Off-book pairs must not provide demand to the reconstructed FIFO queue.
use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn either_leg_can_identify_an_off_book_transfer() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: String| fs::write(dir.path().join(name), text).unwrap();
    let ask = json!({"coin":"X","side":"A","limitPx":"10","oid":1,"sz":"1","isTrigger":false,"tif":"Alo"});
    write(
        "100000_l4_checkpoint.json",
        json!([["X", [[], []]]]).to_string(),
    );
    write(
        "100002_l4_checkpoint.json",
        json!([["X", [[], [ask]]]]).to_string(),
    );
    let stream = |name: &str, first: Value, last: Value| {
        let a = json!({"block_time":"2026-12-17T03:43:01","block_number":100_001,"events":first});
        let b = json!({"block_time":"2026-12-17T03:43:02","block_number":100_002,"events":last});
        write(name, format!("{a}\n{b}\n"));
    };
    stream(
        "node_raw_book_diffs.jsonl",
        json!([{"coin":"X","oid":1,"side":"A","px":"10","raw_book_diff":{"new":{"sz":"1"}}}]),
        json!([]),
    );
    stream(
        "node_order_statuses.jsonl",
        json!([{"status":"open","order":ask}]),
        json!([]),
    );
    let maker = json!(["u",{"coin":"X","oid":8,"side":"A","px":"10","sz":"1","crossed":false,"tid":7,"dir":"Liquidated Cross Long"}]);
    let buyer = json!(["v",{"coin":"X","oid":9,"side":"B","px":"10","sz":"1","crossed":true,"tid":7,"dir":"Open Long"}]);
    for legs in [json!([maker, buyer]), json!([buyer, maker])] {
        stream("node_fills.jsonl", json!([]), legs);
        let output = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
            .arg("holdout")
            .arg(dir.path())
            .args(["X", "0", "--reconstruct"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["window"]["verified_to"], 100_002);
        let tape = &report["reconstruction"]["crossed_tape"];
        assert_eq!(tape["alo"]["reconstructed_only"], 0);
        assert_eq!(tape["coverage"]["off_book_prints"], 1);
        assert_eq!(tape["all_queues"]["input_lots"], 0);
    }
}
