//! Verifies the replay hot path, alone and under the strategy runner, is
//! allocation-free in steady state
//! (ROADMAP.md M2). dhat's counting allocator wraps the system allocator;
//! the allocation count must not move while the whole input replays.
//!
//! The input is the committed fixture. To check a longer extract, name its
//! directory in `HYPERGHOST_DATA` and build with `--release`
//! (`docs/benchmarks.md`).

use hyperghost::replay::{Digest, Replay, ReplayConfig};
use hyperghost::sim::{SimConfig, Simulator};
use hyperghost::strategy::{NoOp, Runner};
use hyperghost::{Market, MultiReplay};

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

    // Node data (ROADMAP.md M26): priority adds (`insertBefore`) go
    // through the same allocation-free book. One profiler per process, so
    // it runs here.
    let (seed, events) = node_fixture();
    let cfg = ReplayConfig {
        check_heights: false,
        ..ReplayConfig::default()
    };
    let mut r = Replay::new(seed, &events, cfg);
    let before = dhat::HeapStats::get().total_blocks;
    let blocks = r.run(|_, _| {});
    let after = dhat::HeapStats::get().total_blocks;
    assert!(blocks.unwrap() > 0);
    assert_eq!(after - before, 0, "node: {} allocations", after - before);
}

/// The public node fixture, verified, as a seeded book and its events.
fn node_fixture() -> (hyperghost::Book, Vec<hyperghost::Event>) {
    use hyperghost::node::{NodeReader, open, read_checkpoint_file, verified_replay};
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
    let scale = hyperghost::Scale::perp(2);
    let ck = |h: u64| {
        read_checkpoint_file(
            format!("{dir}/sol_{h}_l4_checkpoint.json.gz"),
            "SOL",
            scale,
            Some(h),
        )
        .unwrap()
    };
    let cks = [ck(1_260_150_000), ck(1_260_160_000)];
    let data = NodeReader::new("SOL", scale)
        .read(
            open(format!(
                "{dir}/sol_1260150001_1260160000_node_raw_book_diffs.jsonl.gz"
            ))
            .unwrap(),
            open(format!(
                "{dir}/sol_1260150001_1260160000_node_fills.jsonl.gz"
            ))
            .unwrap(),
        )
        .unwrap();
    let (window, _) = verified_replay(&data, &cks, ReplayConfig::default()).unwrap();
    let seed = window.into_replay().book().clone();
    (seed, data.events)
}
