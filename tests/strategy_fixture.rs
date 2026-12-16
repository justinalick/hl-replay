//! M12 strategy runner on the committed fixture: the runner adds nothing to
//! the replay or the simulator.

use std::num::NonZeroU64;

use hl_replay::oxford::Joined;
use hl_replay::replay::{Digest, Replay, ReplayConfig};
use hl_replay::sim::{CancelTiming, OrderId, SimConfig, SimFill, SimOrder, Simulator, Tif};
use hl_replay::strategy::{Ctx, Fees, Runner, Strategy};
use hl_replay::{Scale, Side, Sz};

#[allow(missing_docs, dead_code)]
mod common;

/// The golden digest of `tests/replay_fixture.rs`.
const GOLDEN: u64 = 0x88c7_99c2_5215_d96f;

fn joined() -> Joined {
    common::load().reconciled()
}

fn sim(j: &Joined, latency: u64, cancel_timing: CancelTiming) -> Simulator<'_> {
    let replay = Replay::new(j.seeded_book().unwrap(), &j.events, ReplayConfig::default());
    let cfg = SimConfig {
        latency: NonZeroU64::new(latency).unwrap(),
        cancel_timing,
        ..SimConfig::default()
    };
    Simulator::unverified(replay, cfg)
}

/// Writes the digest and never acts.
struct Digester<'e> {
    events: &'e [hl_replay::Event],
    d: Digest,
}

impl Strategy for Digester<'_> {
    fn on_block(&mut self, ctx: &mut Ctx<'_, '_>) {
        let b = *ctx.block().unwrap();
        self.d.write_block(ctx.book(), self.events, &b, 5);
    }
}

#[test]
fn a_strategy_that_does_nothing_reproduces_the_golden_digest() {
    let j = joined();
    let s = Digester {
        events: &j.events,
        d: Digest::default(),
    };
    let mut r = Runner::new(sim(&j, 1, CancelTiming::BeforeTakers), s);
    assert_eq!(r.run(), Ok(1776));
    assert_eq!(r.strategy().d.0, GOLDEN, "{:#018x}", r.strategy().d.0);
    assert_eq!(r.sim().fills(), &[], "nothing was submitted");
}

/// The README example: one post-only bid of 0.001 BTC at the touch, live
/// two blocks later, run to the end.
fn by_hand(j: &Joined) -> (Vec<SimFill>, SimOrder) {
    let mut s = sim(j, 2, CancelTiming::BeforeTakers);
    let bid = s.book().best_bid().unwrap();
    let id = s.submit(Side::Bid, bid, Sz(100), Tif::Alo);
    while let Some(b) = s.step() {
        b.unwrap();
    }
    (s.fills().to_vec(), *s.order(id))
}

struct OneBid(Option<OrderId>);

impl Strategy for OneBid {
    fn on_start(&mut self, ctx: &mut Ctx<'_, '_>) {
        let bid = ctx.book().best_bid().unwrap();
        self.0 = Some(ctx.submit(Side::Bid, bid, Sz(100), Tif::Alo));
    }
    fn on_block(&mut self, _: &mut Ctx<'_, '_>) {}
}

#[test]
fn a_strategy_with_one_order_reproduces_its_fills() {
    let j = joined();
    let (fills, order) = by_hand(&j);
    assert!(!fills.is_empty(), "the bid trades");
    let mut r = Runner::new(sim(&j, 2, CancelTiming::BeforeTakers), OneBid(None));
    r.run().unwrap();
    assert_eq!(r.sim().fills(), &fills[..]);
    assert_eq!(*r.sim().order(r.strategy().0.unwrap()), order);
    // Byte for byte: the debug form of every fill is the same.
    assert_eq!(format!("{:?}", r.sim().fills()), format!("{fills:?}"));
}

/// Quote both sides at the touch every 50 blocks and pull each quote after
/// 20 blocks (the quoter of `tests/sim_fixture.rs`), by hand.
fn quote_by_hand(j: &Joined, timing: CancelTiming) -> Vec<SimFill> {
    let mut s = sim(j, 2, timing);
    let mut live: Vec<(u64, OrderId)> = Vec::new();
    while let Some(b) = s.step() {
        let b = b.unwrap();
        if b.index % 50 == 0 {
            let (bid, ask) = (s.book().best_bid().unwrap(), s.book().best_ask().unwrap());
            live.push((b.index, s.submit(Side::Bid, bid, Sz(100), Tif::Alo)));
            live.push((b.index, s.submit(Side::Ask, ask, Sz(100), Tif::Alo)));
        }
        for &(at, id) in &live {
            if b.index >= at + 20 {
                s.cancel(id);
            }
        }
        live.retain(|&(at, _)| b.index < at + 20);
    }
    s.fills().to_vec()
}

/// The same quoter as a strategy.
#[derive(Default)]
struct Quoter(Vec<(u64, OrderId)>);

impl Strategy for Quoter {
    fn on_block(&mut self, ctx: &mut Ctx<'_, '_>) {
        let index = ctx.block().unwrap().index;
        if index % 50 == 0 {
            let (bid, ask) = (
                ctx.book().best_bid().unwrap(),
                ctx.book().best_ask().unwrap(),
            );
            self.0
                .push((index, ctx.submit(Side::Bid, bid, Sz(100), Tif::Alo)));
            self.0
                .push((index, ctx.submit(Side::Ask, ask, Sz(100), Tif::Alo)));
        }
        for &(at, id) in &self.0 {
            if index >= at + 20 {
                ctx.cancel(id);
            }
        }
        self.0.retain(|&(at, _)| index < at + 20);
    }
}

#[test]
fn a_quoting_strategy_reproduces_the_quoter_run_by_hand() {
    let j = joined();
    let scale = Scale::for_coin("BTC").unwrap();
    for timing in [CancelTiming::BeforeTakers, CancelTiming::AfterTakers] {
        let fills = quote_by_hand(&j, timing);
        assert!(!fills.is_empty(), "the quotes trade");
        let mut r = Runner::new(sim(&j, 2, timing), Quoter::default());
        r.run().unwrap();
        assert_eq!(r.sim().fills(), &fills[..], "{timing:?}");
        assert_eq!(r.sim().anomalies(), 0);
        let fees = Fees {
            maker: 0.000_15,
            taker: 0.000_45,
        };
        let p = r.pnl(fees, scale).unwrap();
        println!(
            "{timing:?}: {} fills, position {} lots, gross {:.4}, net {:.4}",
            p.fills,
            p.position,
            p.gross(),
            p.net()
        );
        // Every fill is a maker fill: the fee is the maker rate on all of it.
        assert!(p.taker_notional == 0.0 && p.maker_notional > 0.0);
        assert!((p.gross() - p.net() - p.maker_notional * 0.000_15).abs() < 1e-9);
    }
}
