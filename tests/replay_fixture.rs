//! M2 replay on the committed fixture: batch structure, determinism, gaps.

use hl_replay::Class;
use hl_replay::oxford::Joined;
use hl_replay::replay::{Digest, Replay, ReplayConfig};

#[allow(missing_docs, dead_code)]
mod common;

/// Golden digest of the fixture replay (batch bounds, best prices, top five
/// levels per side after every batch). It must match on every platform and
/// every run; a change here is a behavior change and needs a reason.
///
/// History:
/// - `0xd272_e83b_306c_16c3` (0.1.0, 0.1.1): fills took the time of the diff
///   before them.
/// - `0xa3f3_d7cb_016d_6b21`: fills take the block time of their trade. 218
///   fills move one block later, and the fixture has 1,776 timestamp groups
///   instead of 1,766 and 2,727 batches instead of 2,699.
const GOLDEN: u64 = 0xa3f3_d7cb_016d_6b21;

/// Never measure or snapshot an unverified replay.
fn joined() -> Joined {
    common::load().reconciled()
}

fn run(joined: &Joined) -> (u64, Digest, hl_replay::Snapshot) {
    let mut r = Replay::new(
        joined.seeded_book().unwrap(),
        &joined.events,
        ReplayConfig::default(),
    );
    let mut d = Digest::default();
    let n = r
        .run(|book, b| d.write_batch(book, b, 5))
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
    println!("batches {n1} digest {:#018x}", d1.0);
    assert_eq!(d1.0, GOLDEN, "digest changed: {:#018x}", d1.0);
}

#[test]
fn batches_are_in_documented_phase_order() {
    let j = joined();
    let mut r = Replay::new(j.seeded_book().unwrap(), &j.events, ReplayConfig::default());
    let (mut batches, mut multi_per_ts, mut last_ts) = (0u64, 0u64, None);
    r.run(|_, b| {
        batches += 1;
        if last_ts == Some(b.ts_ns) {
            multi_per_ts += 1;
        }
        last_ts = Some(b.ts_ns);
        let ev = &j.events[b.start..b.end];
        assert!(ev.windows(2).all(|w| w[0].class <= w[1].class));
        assert!(
            ev[..b.maker_end - b.start]
                .iter()
                .all(|e| e.class == Class::Maker)
        );
        assert!(
            ev[b.maker_end - b.start..b.cancel_end - b.start]
                .iter()
                .all(|e| e.class == Class::Cancel)
        );
        assert!(
            ev[b.cancel_end - b.start..]
                .iter()
                .all(|e| e.class == Class::Taker)
        );
    })
    .unwrap();
    println!("{batches} batches, {multi_per_ts} share a ts with the previous batch");
    assert!(batches > 1776, "at least one batch per ts group");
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
    };
    let mut r = Replay::new(j.seeded_book().unwrap(), &events, cfg);
    // Removing events breaks the book too, so stop at the first book error;
    // the gap must already have been recorded by then.
    let _ = r.run(|_, _| {});
    assert!(!r.gaps().is_empty(), "60 s hole was not reported");
    println!("{}", r.gaps()[0]);
}
