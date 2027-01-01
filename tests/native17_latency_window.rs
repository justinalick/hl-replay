//! Bounded order latency reads the same block range in both streams.
use hyperghost::order_latency::{LatencyConfig, LogRow, measure, scan_window};
use std::{collections::HashSet, io::Cursor};

#[test]
fn unrelated_typed_fill_errors_cannot_hide_an_in_range_taker() {
    let diffs = concat!(
        r#"{"block_number":1,"block_time":"1970-01-01T00:00:01","events":[]}"#,
        "\n",
        r#"{"block_number":2,"block_time":"1970-01-01T00:00:02","events":[{"coin":"SOL","oid":8,"raw_book_diff":"remove"}]}"#,
        "\n"
    );
    let join = |bad: &str| {
        let fill = r#"{"block_number":2,"events":[["u",{"coin":"SOL","oid":1,"crossed":true}]]}"#;
        let rows = format!("{bad}\n{fill}\n");
        scan_window(
            diffs.as_bytes(),
            Some(Box::new(Cursor::new(rows))),
            "SOL",
            &HashSet::from([1]),
            &(1..=2),
        )
    };
    for height in [0, 3] {
        let row = format!(r#"{{"block_number":{height},"events":false}}"#);
        let data = join(&row).unwrap();
        let log = [LogRow {
            oid: 1,
            sent_ns: 1_500_000_000,
            ..LogRow::default()
        }];
        assert_eq!(
            measure(&data, &log, LatencyConfig::default())
                .place
                .measured,
            1
        );
    }
    for row in [
        r#"{"block_number":2,"events":false}"#,
        r#"{"block_number":3,"block_number":0,"events":[]}"#,
        r#"{"block_number":3,"events":"#,
    ] {
        assert!(join(row).is_err(), "{row}");
    }
}
