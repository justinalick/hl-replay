//! Count heap traffic for ordinary small live records after initialization.
//! Run this integration test alone. The allocator counts the entire process.
use hyperghost::{
    Scale,
    live::{Live, LiveConfig},
};
use std::{
    fs,
    io::Write,
    time::{Duration, Instant},
};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

#[test]
fn warmed_small_blocks_stay_within_allocation_budget() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let ck = root.join("ck");
    fs::create_dir(&ck).unwrap();
    let seed = "sol_1260150000_l4_checkpoint.json.gz";
    fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/node")
            .join(seed),
        ck.join(seed),
    )
    .unwrap();
    let mut streams = ["raw_book_diffs", "fills"].map(|name| {
        let dir = root.join(format!("node_{name}_by_block/hourly/20261216"));
        fs::create_dir_all(&dir).unwrap();
        fs::File::create(dir.join("19")).unwrap()
    });
    let mut cfg = LiveConfig::new(root, &ck, &[("SOL", Scale::perp(2))]);
    cfg.watch = false;
    let mut live = Live::open(cfg).unwrap();
    let mut quiet = u64::MAX;
    let mut active = u64::MAX;
    for i in 1..=256u64 {
        if i == 2 {
            let deadline = Instant::now() + Duration::from_secs(60);
            while live.book("SOL").is_none() {
                assert!(Instant::now() < deadline, "{:?}", live.health());
                live.poll().unwrap();
                live.wait(Duration::from_millis(2));
            }
        }
        let height = 1_260_150_000 + i;
        let diff = if i.is_multiple_of(2) {
            r#"{"oid":1,"coin":"SOL","side":"B","px":"1","raw_book_diff":{"new":{"sz":"1"}}},{"oid":1,"coin":"SOL","side":"B","px":"1","raw_book_diff":"remove"}"#
        } else {
            ""
        };
        for (stream, body) in streams.iter_mut().zip([diff, ""]) {
            writeln!(stream, r#"{{"block_time":"2026-12-16T19:16:31.{i:09}","block_number":{height},"events":[{body}]}}"#).unwrap();
        }
        let start = Instant::now();
        loop {
            let before = dhat::HeapStats::get().total_blocks;
            let p = live.poll().unwrap();
            let used = dhat::HeapStats::get().total_blocks - before;
            if p.blocks == 1 {
                if i > 64 {
                    if diff.is_empty() {
                        quiet = quiet.min(used);
                    } else {
                        active = active.min(used);
                    }
                }
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(30));
            live.wait(Duration::from_millis(1));
        }
    }
    assert_eq!(live.stats().events, 256);
    assert!(live.book("SOL").is_some());
    eprintln!("minimum allocations over 96 polls each: quiet={quiet}, add/remove={active}");
    // Timed directory maintenance and vector growth can coincide with a poll.
    assert_eq!(quiet, 0);
    // Nested events still use serde_json scratch space for raw validation.
    assert!(active <= 4, "{active} allocations on add/remove");
}
