//! The order of paid takers follows their last event, even for shared stamps.
use hyperghost::Scale;
use hyperghost::node::NodeReader;
use serde_json::{Value, json};
use std::fmt::Write;

#[test]
fn payment_totals_and_final_sequence_are_local_to_each_block() {
    let (mut diffs, mut fills) = (String::new(), String::new());
    let mut expected = Vec::new();
    let mut seq = 0;
    for (height, count) in [1_u32, 128, 0, 7, 1].into_iter().enumerate() {
        let mut d = Vec::new();
        let mut f = Vec::new();
        let line = |rows: Vec<Value>| {
            json!({
                "block_time":"2026-12-16T00:00:00.0","block_number":height+1,"events":rows
            })
        };
        for i in 0..count {
            // Reverse taker IDs. Neither hash order nor numeric order
            // should influence the sequence of ranks.
            let taker = 90_000 - i;
            for _ in 0..=(i % 3) {
                let maker = 100_000 + seq;
                d.push(json!({"coin":"SOL","side":"A","oid":maker,"px":"100",
                    "raw_book_diff":{"update":{"origSz":"1","newSz":"0"}}}));
                d.push(json!({"coin":"SOL","side":"A","oid":maker,"px":"100","raw_book_diff":"remove"}));
                f.push(
                    json!(["u",{"coin":"SOL","side":"B","oid":taker,"px":"100","sz":"1",
                    "tid":maker,"time":1,"crossed":true,"priorityGas":"0.25"}]),
                );
                f.push(
                    json!(["v",{"coin":"SOL","side":"A","oid":maker,"px":"100","sz":"1",
                    "tid":maker,"time":1,"crossed":false}]),
                );
                seq += 2;
            }
            let lots = f64::from(1 + i % 3);
            expected.push((u64::from(taker), seq - 1, lots * 0.25, lots * 100.));
        }
        writeln!(diffs, "{}", line(d)).unwrap();
        writeln!(fills, "{}", line(f)).unwrap();
    }
    let data = NodeReader::new("SOL", Scale::perp(2))
        .read(diffs.as_bytes(), fills.as_bytes())
        .unwrap();
    assert_eq!(data.paid_taker_blocks.len(), 4);
    let payments: Vec<_> = data
        .paid_takers
        .iter()
        .map(|p| (p.oid, p.last_seq, p.gas, p.notional))
        .collect();
    assert_eq!(payments, expected);
}
