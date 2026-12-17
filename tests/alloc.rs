//! Verifies the replay hot path, alone and under the strategy runner, is
//! allocation-free in steady state
//! (ROADMAP.md M2). dhat's counting allocator wraps the system allocator;
//! the allocation count must not move while the whole input replays.
//!
//! The input is the committed fixture. To check a longer extract, name its
//! directory in `HL_REPLAY_DATA` and build with `--release`
//! (`docs/benchmarks.md`).

use hl_replay::replay::{Digest, Replay, ReplayConfig};
use hl_replay::sim::{SimConfig, Simulator};
use hl_replay::strategy::{NoOp, Runner};
use hl_replay::{Market, MultiReplay};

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
    for (name, book) in [("copy", seeded.clone()), ("seeded book", seeded.clone())] {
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

    // The same replay under the strategy runner with a strategy that never
    // acts (ROADMAP.md M12): the simulator and the runner add no allocation.
    let replay = Replay::new(seeded.clone(), &joined.events, ReplayConfig::default());
    let mut r = Runner::new(Simulator::unverified(replay, SimConfig::default()), NoOp);
    let before = dhat::HeapStats::get().total_blocks;
    let blocks = r.run();
    let after = dhat::HeapStats::get().total_blocks;
    assert!(blocks.unwrap() > 0);
    assert_eq!(after - before, 0, "runner: {} allocations", after - before);

    // Several markets in one replay (ROADMAP.md M30): the fixture three
    // times under three names, so every oid rests in three books at once.
    let parts = ["BTC", "xyz:BTC", "abc:BTC"]
        .into_iter()
        .map(|c| {
            let r = Replay::new(seeded.clone(), &joined.events, ReplayConfig::default());
            (Market::perp(c, 5), r)
        })
        .collect();
    let mut m = MultiReplay::new(parts).unwrap();
    let mut d = Digest::default();
    let before = dhat::HeapStats::get().total_blocks;
    let blocks = m.run(|_, book, b| d.write_block(book, &joined.events, &b.block, 5));
    let after = dhat::HeapStats::get().total_blocks;
    assert!(blocks.unwrap() > 0);
    assert_eq!(
        after - before,
        0,
        "multi-market: {} allocations",
        after - before
    );
}
