//! Count allocations while a node repeats a run of already seen blocks.
use hyperghost::{
    Scale,
    live::{Live, LiveConfig, Note},
};
use std::{fs, io::Write as _};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

#[test]
fn repeated_lines_reuse_the_unqueued_buffer() {
    let root = tempfile::tempdir().unwrap();
    let mut streams = ["raw_book_diffs", "fills"].map(|s| {
        let dir = root
            .path()
            .join(format!("node_{s}_by_block/hourly/20261201"));
        fs::create_dir_all(&dir).unwrap();
        fs::File::create(dir.join("1")).unwrap()
    });
    let mut cfg = LiveConfig::new(
        root.path(),
        root.path().join("ck"),
        &[("SOL", Scale::perp(2))],
    );
    cfg.watch = false;
    let mut live = Live::open(cfg).unwrap();
    let mut run = String::new();
    for b in 123_456..123_968 {
        use std::fmt::Write as _;
        writeln!(
            run,
            r#"{{"block_number":{b},"block_time":"2026-12-01T01:00:00","events":[]}}"#
        )
        .unwrap();
    }
    for f in &mut streams {
        f.write_all(run.as_bytes()).unwrap();
    }
    assert_eq!(live.poll().unwrap().blocks, 512);
    let _profiler = dhat::Profiler::builder().testing().build();
    let mut best = u64::MAX;
    for i in 1..=3 {
        for f in &mut streams {
            f.write_all(run.as_bytes()).unwrap();
        }
        let before = dhat::HeapStats::get();
        let p = live.poll().unwrap();
        let after = dhat::HeapStats::get();
        let allocations = after.total_blocks - before.total_blocks;
        eprintln!(
            "repeat {i}: {allocations} allocations, {} bytes",
            after.total_bytes - before.total_bytes
        );
        best = best.min(allocations);
        assert_eq!(p.blocks, 0);
        assert!(!p.notes.iter().any(|n| matches!(n, Note::Stopped { .. })));
        for (_, s) in live.stream_counts() {
            assert_eq!(s.duplicates, i * 512);
        }
    }
    // Allow directory scans and repeat notes, but no per-record allocation.
    assert!(best < 128, "{best} allocations for 1,024 repeated records");
}
