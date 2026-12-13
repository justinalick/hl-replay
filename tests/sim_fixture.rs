//! M3 simulator checks on the committed fixture.

use std::num::NonZeroU64;
use std::path::Path;

use hl_replay::oxford::{self, Joined, diff::parse_diffs};
use hl_replay::reconcile::replay_oxford;
use hl_replay::replay::{Replay, ReplayConfig};
use hl_replay::sim::{CancelTiming, SimConfig, Simulator, Status, Tif, validate_queue_model};
use hl_replay::{Scale, Side, Sz};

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

/// Ground truth for the queue model (see `validate_queue_model`).
#[test]
fn queue_model_reproduces_every_historical_fill() {
    let j = joined();
    let v = validate_queue_model(&j.seeded_book().unwrap(), &j.events).unwrap();
    println!("{v:?}");
    assert!(v.mismatches.is_empty(), "{}", v.mismatches.join("\n"));
    assert_eq!((v.mismatch_count, v.anomalies), (0, 0));
    assert_eq!((v.orders, v.trades, v.excluded), (2241, 3246, 36));
    assert_eq!(v.ts_groups, 1766);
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
