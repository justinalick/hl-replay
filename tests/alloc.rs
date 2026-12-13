//! Verifies the replay hot path is allocation-free in steady state
//! (ROADMAP.md M2). dhat's counting allocator wraps the system allocator;
//! the allocation count must not move while the whole fixture replays.

use std::path::Path;

use hl_replay::Scale;
use hl_replay::oxford::{self, diff::parse_diffs};
use hl_replay::reconcile::replay_oxford;
use hl_replay::replay::{Digest, Replay, ReplayConfig};

// dhat's allocator counts every allocation without any `unsafe` in this repo.
#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

#[test]
fn replay_hot_path_does_not_allocate() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let dir = Path::new("tests/fixtures/oxford");
    let scale = Scale::for_coin("BTC").unwrap();
    let diffs = oxford::read_gz(&dir.join("btc_20251201_00_book_diffs.jsonl.gz")).unwrap();
    let stats = oxford::read_gz(&dir.join("btc_20251201_00_order_statuses.bin.gz")).unwrap();
    let statuses = oxford::parse_statuses(&stats).unwrap();
    let joined = oxford::join(
        &parse_diffs(&diffs, "BTC", scale).unwrap(),
        &statuses,
        scale,
    );
    replay_oxford(&joined, &statuses, scale).unwrap_or_else(|v| panic!("{v}"));

    let mut r = Replay::new(
        joined.seeded_book().unwrap(),
        &joined.events,
        ReplayConfig::default(),
    );
    let mut d = Digest::default();
    let before = dhat::HeapStats::get().total_blocks;
    let batches = r.run(|book, b| d.write_batch(book, b, 5));
    let after = dhat::HeapStats::get().total_blocks;
    let batches = batches.unwrap();
    assert!(batches > 0);
    assert_eq!(
        after - before,
        0,
        "{} allocations during {} events",
        after - before,
        joined.events.len()
    );
}
