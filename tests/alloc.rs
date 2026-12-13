//! Verifies the replay hot path is allocation-free in steady state
//! (ROADMAP.md M2). dhat's counting allocator wraps the system allocator;
//! the allocation count must not move while the whole input replays.
//!
//! The input is the committed fixture. To check a longer extract, name its
//! directory in `HL_REPLAY_DATA` and build with `--release`
//! (`docs/benchmarks.md`).

use hl_replay::replay::{Digest, Replay, ReplayConfig};

#[allow(missing_docs, dead_code)]
mod common;

// dhat's allocator counts every allocation without any `unsafe` in this repo.
#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

#[test]
fn replay_hot_path_does_not_allocate() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let joined = common::load_env().reconciled();
    let seeded = joined.seeded_book().unwrap();

    // On the seeded book, and on a copy of it, which is what the benches
    // time.
    for (name, book) in [("copy", seeded.clone()), ("seeded book", seeded)] {
        let mut r = Replay::new(book, &joined.events, ReplayConfig::default());
        let mut d = Digest::default();
        let before = dhat::HeapStats::get().total_blocks;
        let blocks = r.run(|book, b| d.write_block(book, &joined.events, b, 5));
        let after = dhat::HeapStats::get().total_blocks;
        assert!(blocks.unwrap() > 0);
        assert_eq!(
            after - before,
            0,
            "{name}: {} allocations during {} events",
            after - before,
            joined.events.len()
        );
    }
}
