//! No status lines means no status coverage. A line with zero events
//! covers its block even when it cannot explain a particular removal.

use hyperghost::Scale;
use hyperghost::node::NodeReader;

#[test]
fn unexplained_removes_require_an_actual_status_line() {
    let diff = br#"{"block_time":"2026-12-16T00:01:41.5","block_number":101,"events":[{"user":"0xa","oid":1,"coin":"SOL","side":"B","px":"10.0","raw_book_diff":"remove"}]}"#;
    let empty_block = br#"{"block_time":"2026-12-16T00:01:41.5","block_number":101,"events":[]}"#;
    let read = |reader: NodeReader| reader.read(&diff[..], &empty_block[..]).unwrap();
    let base = NodeReader::new("SOL", Scale::perp(2));
    let no_feed = read(base.clone());
    assert_eq!(no_feed.report.removes_unexplained, 0);
    for blank in ["", " \n\t\n"] {
        let absent = read(base.clone().statuses(blank.as_bytes()).unwrap());
        assert_eq!(absent.events, no_feed.events);
        assert_eq!(absent.report, no_feed.report);
    }
    let covered = read(base.statuses(&empty_block[..]).unwrap());
    assert_eq!(covered.report.removes_unexplained, 1);
}
