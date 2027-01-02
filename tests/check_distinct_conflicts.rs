//! Count conflicting heights once, even across more than one restart.
use hyperghost::check::check;
use std::fs;

#[test]
fn alternating_rewrites_count_distinct_conflicting_heights() {
    let dir = tempfile::tempdir().unwrap();
    let day = dir
        .path()
        .join("node_raw_book_diffs_by_block/hourly/20261216");
    fs::create_dir_all(&day).unwrap();
    for hour in 8..=10 {
        let rows = (101..=160)
            .map(|b| format!(r#"{{"block_time":"t","block_number":{b},"events":[{hour}]}}"#))
            .collect::<Vec<_>>();
        fs::write(day.join(hour.to_string()), rows.join("\n")).unwrap();
    }
    let report = check(dir.path()).unwrap();
    let stream = &report.streams[0];
    assert_eq!(stream.repeats, 120);
    assert_eq!(stream.conflict_count, 60);
    assert_eq!(stream.conflicts, (101..=150).collect::<Vec<_>>());
}
