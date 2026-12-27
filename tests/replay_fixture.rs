//! Replay on the committed fixture: block and batch structure, determinism,
//! gaps.

use hyperghost::Class;
use hyperghost::oxford::Joined;
use hyperghost::replay::{Digest, Replay, ReplayConfig};

#[allow(missing_docs, dead_code)]
mod common;

/// Golden digest of the fixture replay (bounds of every block, phase bounds
/// of every batch, best prices and the top five levels per side after every
/// block). It must match on every platform and every run; a change here is
/// a behavior change and needs a reason.
///
/// History:
/// - `0xd272_e83b_306c_16c3` (0.1.0, 0.1.1): fills took the time of the diff
///   before them.
/// - `0xa3f3_d7cb_016d_6b21`: fills take the block time of their trade. 218
///   fills move one block later, and the fixture has 1,776 timestamp groups
///   instead of 1,766 and 2,727 batches instead of 2,699.
/// - `0x88c7_99c2_5215_d96f`: the replay unit is the block (audit finding
///   1). The digest covers 1,776 blocks and their 1,782 batches instead of
///   2,727 "batches": 933 modifies now carry the class of the order they
///   place, exchange-run events (TWAP slices, scheduled cancels) have a
///   class of their own, and side effects take the class of their cause.
const GOLDEN: u64 = 0x88c7_99c2_5215_d96f;

/// Blocks, and blocks the replay splits into several batches.
const BLOCKS: (u64, u64) = (1776, 6);

/// Never measure or snapshot an unverified replay.
fn joined() -> Joined {
    common::load().reconciled()
}

fn run(joined: &Joined) -> (u64, Digest, hyperghost::Snapshot) {
    let mut r = Replay::new(
        joined.seeded_book().unwrap(),
        &joined.events,
        ReplayConfig::default(),
    );
    let mut d = Digest::default();
    let n = r
        .run(|book, b| d.write_block(book, &joined.events, b, 5))
        .unwrap_or_else(|e| panic!("{e}"));
    (n, d, r.book().snapshot())
}

#[test]
fn replay_is_deterministic_and_matches_golden() {
    let j = joined();
    let (n1, d1, s1) = run(&j);
    let (n2, d2, s2) = run(&j);
    assert_eq!((n1, d1), (n2, d2));
    assert!(s1.diff(&s2).is_none());
    println!("blocks {n1} digest {:#018x}", d1.0);
    assert_eq!(n1, BLOCKS.0);
    assert_eq!(d1.0, GOLDEN, "digest changed: {:#018x}", d1.0);
}

/// Audit finding 1: v0.1.1 stepped by batch, and 36% of consecutive steps
/// on the full hour shared a block time. A step is a block: time moves
/// forward on every step.
#[test]
fn every_step_is_a_new_block_time() {
    let j = joined();
    let mut r = Replay::new(j.seeded_book().unwrap(), &j.events, ReplayConfig::default());
    let (mut last_ts, mut at) = (0, 0);
    while let Some(b) = r.step() {
        let b = b.unwrap();
        assert!(b.ts_ns > last_ts, "block {} repeats a block time", b.index);
        assert_eq!(b.start, at, "blocks tile the event stream");
        assert!(j.events[b.start..b.end].iter().all(|e| e.ts_ns == b.ts_ns));
        (last_ts, at) = (b.ts_ns, b.end);
    }
    assert_eq!(at, j.events.len());
    assert_eq!(r.blocks_done(), BLOCKS.0);
}

#[test]
fn batches_are_in_documented_phase_order() {
    let j = joined();
    let mut r = Replay::new(j.seeded_book().unwrap(), &j.events, ReplayConfig::default());
    let (mut blocks, mut split, mut lead_late) = (0u64, 0u64, 0u64);
    r.run(|_, block| {
        blocks += 1;
        split += u64::from(block.batches > 1);
        let mut at = block.start;
        let mut n = 0;
        for b in block.iter_batches(&j.events) {
            assert_eq!((b.block, b.nth, b.start), (block.index, n, at));
            let ev = &j.events[b.start..b.end];
            assert!(ev.windows(2).all(|w| w[0].class <= w[1].class));
            for class in Class::ORDER {
                assert!(j.events[b.phase(class)].iter().all(|e| e.class == class));
            }
            lead_late += u64::from(b.nth > 0 && !b.phase(Class::Lead).is_empty());
            (at, n) = (b.end, n + 1);
        }
        assert_eq!((at, n), (block.end, block.batches));
    })
    .unwrap();
    println!("{blocks} blocks, {split} with several batches");
    assert_eq!((blocks, split), BLOCKS);
    assert_eq!(lead_late, 0, "exchange-run events only open a block");
}

#[test]
fn removing_a_stretch_of_events_is_reported() {
    // Cut 60 s out of the middle: the replay must report a time jump,
    // not continue silently.
    let j = joined();
    let t0 = j.events[0].ts_ns;
    let events: Vec<_> = j
        .events
        .iter()
        .copied()
        .filter(|e| !(t0 + 60_000_000_000..t0 + 120_000_000_000).contains(&e.ts_ns))
        .collect();
    let cfg = ReplayConfig {
        max_time_gap_ns: 5_000_000_000,
        fail_on_gap: false,
        ..ReplayConfig::default()
    };
    let mut r = Replay::new(j.seeded_book().unwrap(), &events, cfg);
    // Removing events breaks the book too, so stop at the first book error;
    // the gap must already have been recorded by then.
    let _ = r.run(|_, _| {});
    assert!(!r.gaps().is_empty(), "60 s hole was not reported");
    println!("{}", r.gaps()[0]);
}
