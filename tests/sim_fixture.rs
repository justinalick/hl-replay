//! M3 simulator checks on the committed fixture.

use std::num::NonZeroU64;
use std::path::Path;

use hl_replay::oxford::{self, Joined, diff::parse_diffs};
use hl_replay::reconcile::replay_oxford;
use hl_replay::replay::{Replay, ReplayConfig};
use hl_replay::sim::{CancelTiming, Queue, SimConfig, Simulator, Status, Tif};
use hl_replay::{Class, EventKind, RemoveReason, Scale, Side, Sz};
use rustc_hash::{FxHashMap, FxHashSet};

const DIR: &str = "tests/fixtures/oxford";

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
    replay_oxford(&joined, &statuses, scale).unwrap_or_else(|v| panic!("{v}"));
    joined
}

/// Ground truth for the queue model: put a virtual order in the exact queue
/// position of every historical order that ever traded, with the same size.
/// Under FIFO the virtual twin must fill as much as the historical order by
/// the end of every `ts`, and never because of another order's trades.
#[test]
fn queue_model_reproduces_every_historical_fill() {
    struct Twin {
        q: Queue,
        got: u64,
        want: u64,
        removed: bool,
        filled_out: bool,
    }
    let j = joined();
    // Orders that were resized (reduce-only clips) or skipped by the matching
    // engine (taker-phase cancels: reduce-only, self-trade, margin) are not
    // plain FIFO orders; a hypothetical order in their place behaves
    // differently by design, so they get no twin.
    let special: FxHashSet<u64> = j
        .events
        .iter()
        .filter(|e| {
            matches!(e.kind, EventKind::Resize { .. })
                || (e.class == Class::Taker
                    && matches!(
                        e.kind,
                        EventKind::Remove {
                            reason: RemoveReason::Cancel(_)
                        }
                    ))
        })
        .map(|e| e.oid)
        .collect();
    let traded: FxHashSet<u64> = j
        .events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::Fill { .. }) && !special.contains(&e.oid))
        .map(|e| e.oid)
        .collect();
    let mut book = j.seeded_book().unwrap();
    let mut twins: FxHashMap<u64, Twin> = FxHashMap::default();
    let twin = |q| Twin {
        q,
        got: 0,
        want: 0,
        removed: false,
        filled_out: false,
    };
    for s in &j.seeds {
        if traded.contains(&s.oid) {
            let (_, q) = Queue::in_place_of(&book, s.oid, s.sz).unwrap();
            twins.insert(s.oid, twin(q));
        }
    }
    let (mut fills, mut groups, mut wrong) = (0u64, 0u64, Vec::new());
    let mut check = |twins: &mut FxHashMap<u64, Twin>, seq: u64| {
        groups += 1;
        for (oid, t) in twins.iter() {
            if t.got != t.want && wrong.len() < 5 {
                wrong.push(format!(
                    "ts group ending before event {seq}: twin of {oid} filled {}, history {}",
                    t.got, t.want
                ));
            }
            assert_eq!(t.q.anomalies(), 0, "oid {oid}");
        }
        twins.retain(|_, t| !t.removed);
    };
    for (i, e) in j.events.iter().enumerate() {
        if i > 0 && e.ts_ns != j.events[i - 1].ts_ns {
            check(&mut twins, e.seq);
        }
        for (&oid, t) in &mut twins {
            // A filled twin may still collect size owed to it later in the
            // same ts; a canceled one stops at its cancel.
            if !t.removed || t.filled_out {
                t.got += t.q.on_event(&book, e);
            }
            if e.oid == oid {
                if let EventKind::Fill { before, after } = e.kind {
                    t.want += before.0 - after.0;
                    fills += 1;
                }
            }
        }
        book.apply(e).unwrap();
        match e.kind {
            EventKind::Add { sz, .. } if traded.contains(&e.oid) => {
                let (_, q) = Queue::in_place_of(&book, e.oid, sz).unwrap();
                twins.insert(e.oid, twin(q));
            }
            EventKind::Remove { reason } => {
                if let Some(t) = twins.get_mut(&e.oid) {
                    t.removed = true;
                    t.filled_out = reason == RemoveReason::Fill;
                }
            }
            _ => {}
        }
    }
    check(&mut twins, u64::MAX);
    println!(
        "{} traded orders, {fills} trades reproduced over {groups} ts groups; {} special orders excluded",
        traded.len(),
        special.len()
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(fills > 3000);
}

/// Quote both sides at the touch every 50 batches, cancel after 20 batches.
fn quote(joined: &Joined, timing: CancelTiming) -> (u64, u64, u64) {
    let replay = Replay::new(
        joined.seeded_book().unwrap(),
        &joined.events,
        ReplayConfig::default(),
    );
    let cfg = SimConfig {
        latency: NonZeroU64::new(2).unwrap(),
        cancel_timing: timing,
    };
    let mut s = Simulator::new(replay, cfg);
    let mut live = Vec::new();
    let mut ids = Vec::new();
    while let Some(b) = s.step() {
        let b = b.unwrap();
        if b.index % 50 == 0 {
            let (bid, ask) = (s.book().best_bid().unwrap(), s.book().best_ask().unwrap());
            for id in [
                s.submit(Side::Bid, bid, Sz(100), Tif::Alo),
                s.submit(Side::Ask, ask, Sz(100), Tif::Alo),
            ] {
                live.push((b.index, id));
                ids.push(id);
            }
        }
        let mut cancel = Vec::new();
        live.retain(|&(at, id)| {
            let old = b.index >= at + 20;
            if old {
                cancel.push(id);
            }
            !old
        });
        for id in cancel {
            s.cancel(id);
        }
    }
    let filled: u64 = s.fills().iter().map(|f| f.sz.0).sum();
    let full = ids
        .iter()
        .filter(|&&id| s.order(id).status == Status::Filled)
        .count();
    assert_eq!(s.anomalies(), 0);
    (ids.len() as u64, full as u64, filled)
}

#[test]
fn quoting_at_the_touch_is_deterministic_and_cancel_order_matters() {
    let j = joined();
    let before = quote(&j, CancelTiming::BeforeTakers);
    assert_eq!(before, quote(&j, CancelTiming::BeforeTakers));
    let after = quote(&j, CancelTiming::AfterTakers);
    println!("orders, fully filled, lots filled: before takers {before:?}, after {after:?}");
    assert!(before.2 > 0);
    assert!(after.2 >= before.2, "a later cancel can only add fills");
}
