//! M3 simulator checks on the committed fixture.

use std::num::NonZeroU64;

use hyperghost::oxford::Joined;
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{
    CancelTiming, OrderId, SimConfig, Simulator, Status, Tif, validate_queue_model,
};
use hyperghost::{Side, Sz};

#[allow(missing_docs, dead_code)]
mod common;

fn joined() -> Joined {
    common::load().reconciled()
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
    assert_eq!(v.blocks, 1776);
}

/// Quote both sides at the touch every 50 blocks, cancel after 20 blocks.
fn quote(joined: &Joined, timing: CancelTiming) -> (u64, u64, u64) {
    let replay = Replay::new(
        joined.seeded_book().unwrap(),
        &joined.events,
        ReplayConfig::default(),
    );
    let cfg = SimConfig {
        latency: NonZeroU64::new(2).unwrap(),
        cancel_timing: timing,
        ..SimConfig::default()
    };
    let mut s = Simulator::unverified(replay, cfg);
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

/// Audit finding 1: v0.1.1 counted latency in batches, and a block of this
/// fixture often held several, so an order delayed by one step could act
/// inside the block it had just seen. Latency counts blocks: an order
/// submitted after a block is pending until the next block time, and every
/// fill it gets is later than the block it reacted to.
#[test]
fn an_order_never_acts_in_the_block_it_reacted_to() {
    let j = joined();
    let replay = Replay::new(j.seeded_book().unwrap(), &j.events, ReplayConfig::default());
    let mut s = Simulator::unverified(replay, SimConfig::default());
    assert_eq!(SimConfig::default().latency.get(), 1);
    // Per order: the time of the block it was submitted after.
    let mut seen_ts: Vec<u64> = Vec::new();
    let mut last: Option<OrderId> = None;
    while let Some(b) = s.step() {
        let b = b.unwrap();
        if let Some(id) = last {
            let o = s.order(id);
            assert_eq!(o.live_block, b.index);
            assert_ne!(o.status, Status::Pending, "live in the next block");
            assert!(b.ts_ns > seen_ts[id.0 as usize]);
        }
        // Join the best bid after every block, and pull the quote placed
        // five blocks ago.
        let bid = s.book().best_bid().unwrap();
        let id = s.submit(Side::Bid, bid, Sz(100), Tif::Alo);
        assert_eq!(s.order(id).status, Status::Pending);
        assert_eq!(s.order(id).live_block, b.index + 1);
        seen_ts.push(b.ts_ns);
        if let Some(old) = id.0.checked_sub(5) {
            s.cancel(OrderId(old));
        }
        last = Some(id);
    }
    assert_eq!(seen_ts.len(), 1776);
    assert!(!s.fills().is_empty(), "the quotes trade");
    for f in s.fills() {
        assert!(f.block >= s.order(f.id).live_block);
        assert!(
            f.ts_ns > seen_ts[f.id.0 as usize],
            "order {:?} filled at the time of the block it reacted to",
            f.id
        );
    }
    assert_eq!(s.anomalies(), 0);
}

/// `Simulator::verified` runs the same simulation as the unchecked path on
/// a window that reconciles, and reports the window's reconciliation counts.
#[test]
fn verified_simulator_matches_the_unchecked_path() {
    let f = common::load();
    let j = f.join();
    let window =
        hyperghost::reconcile::verified_replay(&j, &f.statuses, f.scale, ReplayConfig::default())
            .unwrap();
    assert_eq!(window.report().blocks, 1776);
    let run = |mut s: Simulator<'_>| {
        let bid = s.book().best_bid().unwrap();
        let id = s.submit(Side::Bid, bid, Sz(100), Tif::Alo);
        while let Some(b) = s.step() {
            b.unwrap();
        }
        (s.order(id).filled, s.fills().len())
    };
    let checked = run(Simulator::verified(window, SimConfig::default()));
    let replay = Replay::new(j.seeded_book().unwrap(), &j.events, ReplayConfig::default());
    let unchecked = run(Simulator::unverified(replay, SimConfig::default()));
    assert_eq!(checked, unchecked);
}
