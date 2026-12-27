//! ROADMAP M37 on the three committed fixtures (SOL and xyz:GOLD node data,
//! Oxford BTC): orders of one strategy share the traded lots. Sharing
//! changes nothing for a strategy with at most one order open per side, and
//! gives a ladder what impact mode gives it. That no block's fills exceed
//! what traded is a property of `tests/spec.rs`.

use std::num::NonZeroU64;

use hyperghost::node::{NodeReader, open, read_checkpoint_file, verified_replay};
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{Flow, OrderId, SimConfig, SimFill, SimOrder, Simulator, Status, Tif};
use hyperghost::strategy::{Ctx, Runner, Strategy};
use hyperghost::{Book, Event, Px, Scale, Side, Sz};

#[allow(missing_docs, dead_code)]
mod common;

struct Fixture {
    name: &'static str,
    start: Book,
    events: Vec<Event>,
    paid: Option<Vec<u64>>,
    /// Order size, about $1,000 of the coin.
    lots: u64,
}

fn node(coin: &'static str, scale: Scale, base: &str, seed: u64, end: u64, lots: u64) -> Fixture {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
    let files = format!("{dir}/{base}_{}_{end}", seed + 1);
    let mut reader = NodeReader::new(coin, scale);
    if let Ok(s) = open(format!("{files}_node_order_statuses.jsonl.gz")) {
        reader = reader.statuses(s).unwrap();
    }
    let data = reader
        .read_files(
            format!("{files}_node_raw_book_diffs.jsonl.gz"),
            format!("{files}_node_fills.jsonl.gz"),
        )
        .unwrap();
    let ck = |h: u64| {
        let path = format!("{dir}/{base}_{h}_l4_checkpoint.json.gz");
        read_checkpoint_file(path, coin, scale, Some(h)).unwrap()
    };
    let (window, _) =
        verified_replay(&data, &[ck(seed), ck(end)], ReplayConfig::default()).unwrap();
    let replay = window.into_replay();
    Fixture {
        name: coin,
        start: replay.book().clone(),
        events: replay.events().to_vec(),
        paid: Some(data.paid_taker_blocks.clone()),
        lots,
    }
}

fn sol() -> Fixture {
    let (seed, end) = (1_260_150_000, 1_260_160_000);
    node("SOL", Scale::perp(2), "node/sol", seed, end, 700)
}

fn all() -> Vec<Fixture> {
    let j = common::load().reconciled();
    let btc = Fixture {
        name: "BTC",
        start: j.seeded_book().unwrap(),
        events: j.events,
        paid: None,
        lots: 1_100,
    };
    let (seed, end) = (1_260_580_000, 1_260_590_000);
    let base = "node_hip3/xyzGOLD";
    let gold = node("xyz:GOLD", Scale::perp(4), base, seed, end, 2_500);
    vec![sol(), gold, btc]
}

impl Fixture {
    fn run<S: Strategy>(&self, s: S, latency: u64, flow: Flow, impact: bool) -> Runner<'_, S> {
        let replay = Replay::new(
            self.start.clone(),
            &self.events,
            ReplayConfig {
                check_heights: self.paid.is_none(),
                ..ReplayConfig::default()
            },
        );
        let cfg = SimConfig {
            latency: NonZeroU64::new(latency).unwrap(),
            flow,
            impact,
            ..SimConfig::default()
        };
        let mut sim = Simulator::unverified(replay, cfg);
        if let Some(p) = &self.paid {
            sim = sim.with_paid_takers(p.iter().copied());
        }
        let mut r = Runner::new(sim, s);
        r.run().unwrap();
        r
    }
}

/// At most one open order per side: joins the best price, follows it by
/// modify, and sends every fourth new order across the spread, as a GTC or
/// an IOC order.
struct OnePerSide {
    lots: u64,
    open: [Option<OrderId>; 2],
    sent: u64,
}

impl Strategy for OnePerSide {
    fn on_block(&mut self, ctx: &mut Ctx<'_, '_>) {
        let (Some(bid), Some(ask)) = (ctx.book().best_bid(), ctx.book().best_ask()) else {
            return;
        };
        for (i, side, near, far) in [(0, Side::Bid, bid, ask), (1, Side::Ask, ask, bid)] {
            let open = self.open[i].map(|id| (id, *ctx.order(id)));
            match open {
                Some((id, o)) if o.status == Status::Resting => {
                    if o.px != near {
                        self.open[i] = Some(ctx.modify(id, near, Sz(self.lots)));
                    }
                }
                Some((_, o)) if o.status == Status::Pending => {}
                _ => {
                    self.sent += 1;
                    let (px, tif) = match self.sent % 8 {
                        0 => (far, Tif::Gtc),
                        4 => (far, Tif::Ioc),
                        _ => (near, Tif::Alo),
                    };
                    self.open[i] = Some(ctx.submit(side, px, Sz(self.lots), tif));
                }
            }
        }
    }
}

fn outcome<S: Strategy>(r: &Runner<'_, S>) -> (Vec<SimOrder>, Vec<SimFill>, u64) {
    let s = r.sim();
    (s.orders().to_vec(), s.fills().to_vec(), s.anomalies())
}

#[test]
fn one_order_per_side_fills_as_if_it_were_alone() {
    for f in all() {
        for latency in [1, 3] {
            let run = |flow| {
                let s = OnePerSide {
                    lots: f.lots,
                    open: [None; 2],
                    sent: 0,
                };
                outcome(&f.run(s, latency, flow, false))
            };
            let (shared, alone) = (run(Flow::Shared), run(Flow::PerOrder));
            println!("{} at {latency}: {} fills", f.name, shared.1.len());
            assert!(shared.1.len() > 20, "{}: too few fills", f.name);
            assert!(shared == alone, "{} at latency {latency}", f.name);
        }
    }
}

/// `n` bids of 50 SOL on neighboring ticks from the best bid down, sent
/// again every 50 blocks: the ladder ROADMAP M37 was measured with.
struct Ladder {
    n: i64,
    blocks: u64,
    open: Vec<OrderId>,
}

impl Strategy for Ladder {
    fn on_block(&mut self, ctx: &mut Ctx<'_, '_>) {
        self.blocks += 1;
        if self.blocks % 50 != 1 {
            return;
        }
        for id in self.open.drain(..) {
            ctx.cancel(id);
        }
        let best = ctx.book().best_bid().unwrap();
        for i in 0..self.n {
            // Five significant figures: at 53.862 a tick is 0.001, or 10
            // units of a price with 4 decimals.
            let px = Px(best.0 - 10 * i);
            self.open
                .push(ctx.submit(Side::Bid, px, Sz(5_000), Tif::Alo));
        }
    }
}

#[test]
fn a_ladder_fills_each_lot_once() {
    let f = sol();
    assert_eq!(Scale::perp(2).px_decimals, 4);
    let run = |n, flow, impact| {
        let s = Ladder {
            n,
            blocks: 0,
            open: Vec::new(),
        };
        let fills = outcome(&f.run(s, 2, flow, impact)).1;
        (fills.iter().map(|x| x.sz.0).sum::<u64>(), fills)
    };
    // The factors in docs/limits.md, in hundredths.
    for (n, factor) in [(1, 100), (3, 145), (5, 182), (10, 275)] {
        let (shared, fills) = run(n, Flow::Shared, false);
        let (alone, _) = run(n, Flow::PerOrder, false);
        println!("{n} bids: {shared} lots shared, {alone} each on its own");
        // Post-only orders take nothing, so impact mode adds nothing.
        assert!(fills == run(n, Flow::Shared, true).1, "{n} bids");
        let hundredths = (200 * alone / shared).div_ceil(2);
        assert_eq!(hundredths, factor, "{n} bids");
    }
}
