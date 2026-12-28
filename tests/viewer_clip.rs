//! The viewer's clip (`viewer/clip.json`): it is what the generator writes,
//! and decoding it gives the engine's book after every block.

use std::collections::BTreeMap;

use hyperghost::Side;
use hyperghost::clip::{self, Clip, Kind};
use hyperghost::oxford::Joined;
use hyperghost::replay::{Replay, ReplayConfig};
use serde_json::Value;

#[allow(missing_docs, dead_code)]
mod common;

/// Window of the committed clip, seconds after the fixture's first block.
const WINDOW: (u64, u64) = (60, 120);

fn joined() -> Joined {
    common::load().reconciled()
}

fn record(joined: &Joined) -> Clip {
    let scale = common::load().scale;
    let t0 = joined.events[0].ts_ns;
    let mut r = Replay::new(
        joined.seeded_book().unwrap(),
        &joined.events,
        ReplayConfig::default(),
    );
    Clip::record(
        &mut r,
        scale,
        "BTC",
        "test",
        t0 + WINDOW.0 * 1_000_000_000,
        t0 + WINDOW.1 * 1_000_000_000,
    )
    .unwrap()
}

/// Price -> (total, count) for one side, decoded from JSON levels.
type LevelMap = BTreeMap<i64, (i64, i64)>;

fn decode_levels(v: &Value) -> LevelMap {
    v.as_array()
        .unwrap()
        .iter()
        .map(|l| {
            let l: Vec<i64> = l
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_i64().unwrap())
                .collect();
            (l[0], (l[1], l[2]))
        })
        .collect()
}

fn ints(v: &Value, key: &str) -> Vec<i64> {
    v[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_i64().unwrap())
        .collect()
}

fn engine_side(book: &hyperghost::Book, side: Side, base: i64) -> LevelMap {
    clip::levels(book, side, base)
        .into_iter()
        .map(|[p, t, c]| (p, (t, c)))
        .collect()
}

#[test]
fn decoded_clip_matches_the_engine_after_every_block() {
    let joined = joined();
    let json = record(&joined).to_json().unwrap();
    let clip: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(clip["format"], clip::FORMAT);
    let base = clip["px_base"].as_i64().unwrap();
    let mut book = [
        decode_levels(&clip["init"]["bids"]),
        decode_levels(&clip["init"]["asks"]),
    ];
    let (side, px, kind, delta) = (
        ints(&clip["ev"], "side"),
        ints(&clip["ev"], "px"),
        ints(&clip["ev"], "kind"),
        ints(&clip["ev"], "d"),
    );
    let ends = ints(&clip["blocks"], "end");
    assert!(ends.len() > 500, "the window holds {} blocks", ends.len());

    // A second replay, stepped to the start of the window, is the reference.
    let t0 = joined.events[0].ts_ns;
    let mut engine = Replay::new(
        joined.seeded_book().unwrap(),
        &joined.events,
        ReplayConfig::default(),
    );
    while joined.events[engine.position()].ts_ns < t0 + WINDOW.0 * 1_000_000_000 {
        engine.step().unwrap().unwrap();
    }
    assert_eq!(book[0], engine_side(engine.book(), Side::Bid, base));
    assert_eq!(book[1], engine_side(engine.book(), Side::Ask, base));

    let mut at = 0;
    for (block, &end) in ends.iter().enumerate() {
        for i in at..usize::try_from(end).unwrap() {
            let levels = &mut book[usize::try_from(side[i]).unwrap()];
            let k = match kind[i] {
                0 => Kind::Add,
                1 => Kind::Fill,
                2 => Kind::Resize,
                3 => Kind::Cancel,
                4 => Kind::SystemCancel,
                5 => Kind::FillRemove,
                6 => Kind::Remove,
                other => panic!("unknown kind {other}"),
            };
            let l = levels.entry(px[i]).or_insert((0, 0));
            l.0 += delta[i];
            l.1 += i64::from(k.count_delta());
            assert!(l.0 >= 0 && l.1 >= 0, "event {i}: level below zero");
            if l.1 == 0 {
                assert_eq!(l.0, 0, "event {i}: an empty level keeps size");
                levels.remove(&px[i]);
            }
        }
        at = usize::try_from(end).unwrap();
        engine.step().unwrap().unwrap();
        assert_eq!(
            book[0],
            engine_side(engine.book(), Side::Bid, base),
            "bids after block {block}"
        );
        assert_eq!(
            book[1],
            engine_side(engine.book(), Side::Ask, base),
            "asks after block {block}"
        );
    }
}

/// The committed clip is exactly what the generator writes, so the viewer
/// never plays data the tests have not checked. Regenerate with the command
/// in `examples/viewer_clip.rs` after any change to replay output.
#[test]
fn committed_clip_is_reproducible() {
    let joined = joined();
    let scale = common::load().scale;
    let t0 = joined.events[0].ts_ns;
    let mut r = Replay::new(
        joined.seeded_book().unwrap(),
        &joined.events,
        ReplayConfig::default(),
    );
    let source = include_str!("../viewer/SOURCE.txt").trim_end();
    let clip = Clip::record(
        &mut r,
        scale,
        "BTC",
        source,
        t0 + WINDOW.0 * 1_000_000_000,
        t0 + WINDOW.1 * 1_000_000_000,
    )
    .unwrap();
    let committed = std::fs::read_to_string("viewer/clip.json").unwrap();
    assert!(committed.len() < 2_000_000, "clip over the 2 MB budget");
    assert!(
        clip.to_json().unwrap() == committed,
        "viewer/clip.json is stale; regenerate it"
    );
}

/// `len` and `is_empty` count the events of the recorded blocks.
#[test]
fn len_counts_the_events_in_the_window() {
    let joined = joined();
    let t0 = joined.events[0].ts_ns;
    let (from, to) = (t0 + WINDOW.0 * 1_000_000_000, t0 + WINDOW.1 * 1_000_000_000);
    let in_window = joined
        .events
        .iter()
        .filter(|e| (from..to).contains(&e.ts_ns))
        .count();
    assert!(in_window > 1, "the window holds {in_window} events");
    let clip = record(&joined);
    assert_eq!(clip.len(), in_window);
    assert!(!clip.is_empty());

    // A window that ends where it starts records nothing.
    let mut r = Replay::new(
        joined.seeded_book().unwrap(),
        &joined.events,
        ReplayConfig::default(),
    );
    let none = Clip::record(&mut r, common::load().scale, "BTC", "test", from, from).unwrap();
    assert_eq!(none.len(), 0);
    assert!(none.is_empty());
}
