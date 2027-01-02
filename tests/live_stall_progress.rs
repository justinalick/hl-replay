//! Processing buffered blocks is distinct from waiting for a writer.
use hyperghost::Scale;
use hyperghost::check::Stream;
use hyperghost::live::{Live, LiveConfig, Note};
use std::fs;
use std::time::Duration;

#[test]
fn catching_up_does_not_stall_on_the_next_unprobed_block() {
    let dir = tempfile::tempdir().unwrap();
    let path = |stream: &str| {
        dir.path()
            .join(format!("node_{stream}_by_block/hourly/20261201/1"))
    };
    let row = |b: u64| {
        format!("{{\"block_number\":{b},\"block_time\":\"2026-12-01T01:00:00\",\"events\":[]}}\n")
    };
    for stream in ["fills", "raw_book_diffs"] {
        let file = path(stream);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        // Keep another whole block beyond the first 4 MiB read. The
        // threshold may expire during decoding, but the writer is ahead.
        let first = row(123_455);
        let mut data = vec![b' '; (4 << 20) - first.len()];
        data.extend_from_slice(first.as_bytes());
        data.extend_from_slice(row(123_456).as_bytes());
        fs::write(file, data).unwrap();
    }
    let mut cfg = LiveConfig::new(
        dir.path(),
        dir.path().join("ck"),
        &[("SOL", Scale::perp(2))],
    );
    cfg.watch = false;
    cfg.max_read_ahead = 1;
    cfg.stall = Duration::from_nanos(1);
    let mut live = Live::open(cfg).unwrap();
    let stalls = |live: &mut Live| {
        live.poll()
            .unwrap()
            .notes
            .into_iter()
            .filter_map(|note| match note {
                Note::Stall { stream, block, .. } => Some((stream, block)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let first = stalls(&mut live);
    assert_eq!(live.head().unwrap().0, 123_455);
    assert!(first.is_empty(), "{first:?}");
    assert!(stalls(&mut live).is_empty());
    assert_eq!(live.head().unwrap().0, 123_456);
    std::thread::sleep(Duration::from_millis(1));
    assert_eq!(stalls(&mut live), [(Stream::Diffs, 123_457)]);
    assert!(stalls(&mut live).is_empty());
    let append = |stream, block| {
        use std::io::Write as _;
        fs::OpenOptions::new()
            .append(true)
            .open(path(stream))
            .unwrap()
            .write_all(row(block).as_bytes())
            .unwrap();
    };
    append("fills", 123_457);
    append("raw_book_diffs", 123_457);
    append("raw_book_diffs", 123_458);
    assert!(stalls(&mut live).is_empty());
    std::thread::sleep(Duration::from_millis(1));
    assert_eq!(stalls(&mut live), [(Stream::Fills, 123_458)]);
    append("fills", 123_458);
    assert!(stalls(&mut live).is_empty());
    assert_eq!(live.head().unwrap().0, 123_458);
}
