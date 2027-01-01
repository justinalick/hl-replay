//! A position transfer is neither a taker landing nor a maker trade.
use hyperghost::order_latency::{LatencyConfig, LogRow, measure, reason, scan};
use serde_json::json;
use std::{collections::HashSet, io::Cursor};

#[test]
fn either_leg_can_identify_a_transfer_even_when_only_one_oid_is_tracked() {
    let diffs = concat!(
        r#"{"block_number":1,"block_time":"1970-01-01T00:00:01","events":[]}"#,
        "\n",
        r#"{"block_number":2,"block_time":"1970-01-01T00:00:02","events":[{"coin":"SOL","oid":3,"raw_book_diff":"remove"}]}"#,
        "\n"
    );
    let ids = [1, 2, 3, 4];
    let log = ids.map(|oid| LogRow {
        oid,
        sent_ns: 1_100_000_000,
        cancel_sent_ns: (oid == 3).then_some(1_500_000_000),
        ..LogRow::default()
    });
    let mut events = [
        json!(["a",{"coin":"SOL","oid":1,"crossed":true,"tid":10,"dir":"Close Long"}]),
        json!(["b",{"coin":"SOL","oid":8,"crossed":false,"tid":10,"dir":"Liquidated Isolated Long"}]),
        json!(["a",{"coin":"SOL","oid":2,"crossed":true,"dir":"Net Child Vaults"}]),
        json!(["a",{"coin":"SOL","oid":3,"crossed":false,"tid":20}]),
        json!(["b",{"coin":"SOL","oid":9,"crossed":true,"tid":20,"dir":"Auto-Deleveraging"}]),
        json!(["a",{"coin":"SOL","oid":4,"crossed":true,"tid":30,"dir":"Open Long"}]),
        json!(["b",{"coin":"BTC","oid":9,"crossed":false,"tid":30,"dir":"Net Child Vaults"}]),
    ];
    // The latency reader also accepts IDs quoted by JSON adapters.
    // Only the SOL pair should match, regardless of which leg is quoted.
    for i in 0..4 {
        if i == 2 {
            events[1][1]["tid"] = json!("10");
            events[3][1]["tid"] = json!("20");
            events[6][1]["tid"] = json!("30");
        }
        let fills = json!({"block_number":2,"events":events}).to_string();
        let data = scan(
            diffs.as_bytes(),
            Some(Box::new(Cursor::new(fills))),
            "SOL",
            &HashSet::from(ids),
        )
        .unwrap();
        let report = measure(&data, &log, LatencyConfig::default());
        assert_eq!(report.place.measured, 1);
        assert_eq!(report.place.excluded[reason::NOT_IN_DATA], 3);
        assert_eq!(report.orders[0].oid, 4);
        assert_eq!(report.cancel.measured, 1);
        events.reverse();
    }
}
