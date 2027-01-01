//! The next recorded block need not be the next chain block.
use hyperghost::{
    live::demo::local_time,
    order_latency::{LatencyConfig, LatencyReport, measure, scan},
};
use serde_json::json;
use std::{collections::HashSet, fmt::Write as _};

fn report(heights: &[u64], write_ms: u64) -> LatencyReport {
    let mut lines = String::new();
    for &height in heights {
        let t = 1_797_448_590_000_000_000 + height * 100_000_000;
        let row = json!({
            "block_number":height, "block_time":local_time(t),
            "local_time":local_time(t+write_ms*1_000_000),
            "events":[{"coin":"SOL","oid":height,"raw_book_diff":{"new":{"sz":"1"}}}]
        });
        writeln!(lines, "{row}").unwrap();
    }
    let data = scan(lines.as_bytes(), None, "SOL", &HashSet::new()).unwrap();
    measure(&data, &[], LatencyConfig::default())
}

#[test]
fn only_consecutive_heights_measure_a_single_block_interval() {
    assert_eq!(report(&[1, 2, 5, 8], 50).block_interval_ms, Some(100.0));
    assert_eq!(report(&[1, 4, 7], 50).block_interval_ms, None);
}

#[test]
fn floor_needs_an_unbroken_run_through_the_first_later_stamp() {
    // Each write sees two more blocks stamped. Even when the last
    // stamped height is present, a gap can hide other stamped blocks.
    assert_eq!(report(&[1, 2, 3, 4], 250).floor_replay_blocks, Some([3, 3]));
    assert_eq!(report(&[1, 3, 4], 250).floor_replay_blocks, None);
    assert_eq!(report(&[1, 2, 4], 250).floor_replay_blocks, None);
    assert_eq!(
        report(&[1, 2, 4, 5, 6, 7], 250).floor_replay_blocks,
        Some([3, 3])
    );
}
