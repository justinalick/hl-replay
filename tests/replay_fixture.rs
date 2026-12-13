//! M2 replay on the committed fixture: batch structure, determinism, gaps.

use std::path::Path;

use hl_replay::oxford::{self, Joined, diff::parse_diffs};
use hl_replay::reconcile::replay_oxford;
use hl_replay::replay::{Digest, Replay, ReplayConfig};
use hl_replay::{Class, Scale};

const DIR: &str = "tests/fixtures/oxford";

/// Golden digest of the fixture replay (batch bounds, best prices, top five
/// levels per side after every batch). It must match on every platform and
/// every run; a change here is a behavior change and needs a reason.
const GOLDEN: u64 = 0xd272_e83b_306c_16c3;

fn joined() -> Joined {
    let scale = Scale::for_coin("BTC").unwrap();
    let diffs =
        oxford::read_gz(&Path::new(DIR).join("btc_20251201_00_book_diffs.jsonl.gz")).unwrap();
    let stats =
        oxford::read_gz(&Path::new(DIR).join("btc_20251201_00_order_statuses.bin.gz")).unwrap();
    let statuses = oxford::parse_statuses(&stats).unwrap();
    let joined = oxford::join(
        &parse_diffs(&diffs, "BTC", scale).unwrap(),
        &statuses,
        scale,
    );
    // Never measure or snapshot an unverified replay.
    replay_oxford(&joined, &statuses, scale).unwrap_or_else(|v| panic!("{v}"));
    joined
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
    assert!(batches > 1766, "at least one batch per ts group");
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
