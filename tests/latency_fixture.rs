//! M15 latency measures on the committed fixture.

use std::num::NonZeroU64;

use hyperghost::latency::{self, MAX_DELAY, Quoter};
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{SimConfig, Simulator, Status};
use hyperghost::strategy::{Fees, Runner};
use hyperghost::{Scale, Side};

#[allow(missing_docs, dead_code)]
mod common;

#[test]
fn every_sweep_and_placebo_is_counted_once() {
    let j = common::load().reconciled();
    let d = latency::reaction_delays(j.seeded_book().unwrap(), &j.events).unwrap();
    let sweeps: u64 = d.sweeps.iter().flatten().sum();
    let placebo: u64 = d.placebo.iter().flatten().sum();
    let ms: u64 = d.sweep_ms.iter().flatten().sum();
    let reacted: u64 = d.sweeps.iter().map(|h| h[1..].iter().sum::<u64>()).sum();
    println!("sweeps {sweeps}, reacted {reacted}, placebo {placebo}");
    println!("sweep delays bid {:?}", &d.sweeps[0][..8]);
    println!("placebo delays bid {:?}", &d.placebo[0][..8]);
    assert!(sweeps > 50, "{sweeps}");
    assert_eq!(ms, reacted, "every reaction has a time");
    // Each block adds one wait per side: a sweep, a placebo, or neither
    // (a fill that cleared no level).
    assert!(sweeps + placebo <= 2 * 1776);
    assert!(
        d.sweeps
            .iter()
            .all(|h| h.len() == usize::try_from(MAX_DELAY).unwrap() + 1)
    );
}

#[allow(clippy::many_single_char_names)]
fn quoter_run(k: u64) -> (u64, f64, u64) {
    let j = common::load().reconciled();
    let scale = Scale::for_coin("BTC").unwrap();
    let replay = Replay::new(j.seeded_book().unwrap(), &j.events, ReplayConfig::default());
    let cfg = SimConfig {
        latency: NonZeroU64::new(1 + k).unwrap(),
        ..SimConfig::default()
    };
    let mut r = Runner::new(Simulator::unverified(replay, cfg), Quoter::new(scale));
    r.run().unwrap();
    let pnl = r.pnl(Fees::ZERO, scale).unwrap();
    let sim = r.sim();
    let q = r.strategy().size();
    // Never more than one live order per side.
    for side in [Side::Bid, Side::Ask] {
        let live = sim
            .orders()
            .iter()
            .filter(|o| o.side == side && o.status == Status::Resting)
            .count();
        assert!(live <= 1, "{live} resting on {side:?}");
    }
    assert_eq!(sim.anomalies(), 0);
    let m = latency::markout_sums(
        sim.fills(),
        |id| sim.order(id).side,
        &r.strategy().mids,
        1_000_000_000,
    );
    println!(
        "k {k}: q {q} lots, {} fills, gross {:.2}, markout sums {m:?}",
        pnl.fills,
        pnl.gross()
    );
    (pnl.fills, pnl.gross(), q)
}

#[test]
fn the_quoter_trades_at_every_latency() {
    let (f0, _, q) = quoter_run(0);
    assert_eq!(q, 1107, "the lot count nearest to $1,000 at the first mid");
    assert!(f0 > 0);
    for k in 1..=5 {
        let (f, _, _) = quoter_run(k);
        assert!(f > 0, "k {k}");
    }
}

/// Impact mode only changes what takers take and how flow is shared among
/// several resting orders on one side. The quoter sends post-only orders,
/// one per side, so its fills are the same with it on.
#[test]
fn impact_mode_leaves_a_one_order_per_side_quoter_unchanged() {
    let j = common::load().reconciled();
    let scale = Scale::for_coin("BTC").unwrap();
    let fills = |impact: bool| {
        let replay = Replay::new(j.seeded_book().unwrap(), &j.events, ReplayConfig::default());
        let cfg = SimConfig {
            impact,
            ..SimConfig::default()
        };
        let mut r = Runner::new(Simulator::unverified(replay, cfg), Quoter::new(scale));
        r.run().unwrap();
        r.sim().fills().to_vec()
    };
    let off = fills(false);
    assert_ne!(off.len(), 0);
    assert_eq!(off, fills(true));
}

#[test]
fn capped_quoter_reserves_pending_and_canceling_orders() {
    let joined = common::load().reconciled();
    let scale = Scale::perp(5);
    let limit = 800;
    for latency in [1, 3, 6] {
        let replay = Replay::new(
            joined.seeded_book().unwrap(),
            &joined.events,
            ReplayConfig::default(),
        );
        let cfg = SimConfig {
            latency: NonZeroU64::new(latency).unwrap(),
            ..SimConfig::default()
        };
        let sim = Simulator::unverified(replay, cfg).with_order_rules(scale);
        let mut runner = Runner::new(sim, Quoter::new(scale).with_inventory_limit(limit));
        let mut position = 0_i128;
        let mut seen = 0;
        while let Some(block) = runner.step() {
            block.unwrap();
            let sim = runner.sim();
            for fill in &sim.fills()[seen..] {
                let lots = i128::from(fill.sz.0);
                match sim.order(fill.id).side {
                    Side::Bid => position += lots,
                    Side::Ask => position -= lots,
                }
                assert!(position.abs() <= i128::from(limit));
            }
            seen = sim.fills().len();
            let (mut low, mut high) = (position, position);
            for id in sim.open_orders() {
                let order = sim.order(id);
                let remaining = i128::from(order.sz.0 - order.filled.0);
                match order.side {
                    Side::Bid => high += remaining,
                    Side::Ask => low -= remaining,
                }
            }
            assert!(low >= -i128::from(limit) && high <= i128::from(limit));
        }
        assert!(seen > 0);
    }
}
