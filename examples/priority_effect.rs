//! What paying for post-only priority buys a one-lot order (ROADMAP M33).
//!
//! Replays a node data window (verified against its checkpoints) with the
//! post-only rates read from the node's `replica_cmds`, and runs the same
//! probe at several rates: every `--every` blocks, a one-lot post-only bid
//! at the best bid, canceled `--every` blocks later. Prints, per rate, the
//! orders that rested, the mean size each went ahead of when placed, the
//! mean size that went ahead of it afterwards, the mean size ahead after
//! placement, the share that filled at all, and the fees charged.
//!
//! ```sh
//! cargo run --release --example priority_effect -- <node data dir> \
//!     <checkpoints dir> BTC 0 <replica_cmds files...> [--every 100] \
//!     [--rates-bps 0,0.01,0.1,1]
//! ```

use std::num::NonZeroU64;

use hyperghost::Side;
use hyperghost::num::Sz;
use hyperghost::priority::{AloRates, read_replica};
use hyperghost::replay::ReplayConfig;
use hyperghost::sim::{Flow, OrderId, SimConfig, Simulator, Status, Tif};
use hyperghost::source::{Loaded, NodeDir, Source, Window};

#[derive(Default)]
struct Row {
    placed: u64,
    rested: u64,
    jumped: u64,
    passed: u64,
    ahead_after: u64,
    filled: u64,
}

fn run(loaded: &Loaded, rates: &AloRates, own: u64, every: u64) -> (Row, u128) {
    let window = loaded
        .verify(ReplayConfig::default())
        .expect("verified window");
    let cfg = SimConfig {
        latency: NonZeroU64::MIN,
        flow: Flow::PerOrder, // each probe is its own question
        ..SimConfig::default()
    };
    let mut sim = Simulator::verified(window, cfg).with_alo_priority(own, rates.rate_map());
    let mut row = Row::default();
    let mut live: Option<(OrderId, bool)> = None;
    let mut blocks = 0u64;
    while let Some(b) = sim.step() {
        b.expect("replay");
        blocks += 1;
        if let Some((id, seen)) = live.as_mut() {
            if !*seen && sim.order(*id).status != Status::Pending {
                *seen = true;
                if let Some(q) = sim.queue_position(*id) {
                    row.ahead_after += q.ahead.0;
                }
            }
        }
        if blocks.is_multiple_of(every) {
            if let Some((id, _)) = live.take() {
                let o = *sim.order(id);
                if let Some((j, p)) = sim.priority_effect(id) {
                    row.rested += 1;
                    row.jumped += j.0;
                    row.passed += p.0;
                    if o.filled.0 > 0 {
                        row.filled += 1;
                    }
                }
                if o.status == Status::Resting {
                    sim.cancel(id);
                }
            }
            if let Some(bid) = sim.book().best_bid() {
                let id = sim.submit(Side::Bid, bid, Sz(1), Tif::Alo);
                row.placed += 1;
                live = Some((id, false));
            }
        }
    }
    (row, sim.alo_priority_fees())
}

#[allow(clippy::cast_precision_loss)] // report figures
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut every = 100u64;
    let mut rates_bps: Vec<f64> = vec![0.0, 0.01, 0.1, 1.0];
    let mut pos = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--every" => every = it.next().and_then(|v| v.parse().ok()).expect("--every n"),
            "--rates-bps" => {
                rates_bps = it
                    .next()
                    .expect("--rates-bps list")
                    .split(',')
                    .map(|v| v.parse().expect("a number"))
                    .collect();
            }
            _ => pos.push(a),
        }
    }
    assert!(
        pos.len() >= 5,
        "usage: <dir> <checkpoints> <COIN> <asset> <replica...>"
    );
    let coin = pos[2].clone();
    let asset: u32 = pos[3].parse().expect("asset id");
    let scale = hyperghost::Scale::for_coin(&coin).expect("BTC, ETH or SOL");
    let mut market = hyperghost::Market::perp(&coin, scale.sz_decimals);
    market.asset = asset;
    let rates = read_replica(
        hyperghost::node::open_many(&pos[4..]).expect("replica files"),
        &[asset],
    )
    .expect("replica_cmds");
    let w = Window::default();
    let files = NodeDir::new(&pos[0], &pos[1]).files(w).expect("node files");
    let loaded = files.load(&market, w).expect("load");
    println!(
        "{coin}: {} post-only orders read; probe every {every} blocks, one lot at the best bid",
        rates.orders.len()
    );
    let sz_div = 10f64.powi(i32::try_from(scale.sz_decimals).unwrap_or(0));
    let px_div = 10f64.powi(i32::try_from(scale.px_decimals).unwrap_or(0));
    println!("sizes in {coin}; filled = share of rested probes with any fill");
    println!("rate bp  placed rested  mean jumped  mean passed  mean ahead  filled  fees USDC");
    for bps in rates_bps {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let own = (bps * 10_000.0).round() as u64;
        let (r, fees) = run(&loaded, &rates, own, every);
        #[allow(clippy::cast_precision_loss)]
        let mean = |x: u64| {
            if r.rested == 0 {
                0.0
            } else {
                x as f64 / r.rested as f64 / sz_div
            }
        };
        println!(
            "{bps:>7} {:>7} {:>6} {:>12.4} {:>12.4} {:>11.4} {:>6.1}% {:.6}",
            r.placed,
            r.rested,
            mean(r.jumped),
            mean(r.passed),
            mean(r.ahead_after),
            100.0 * r.filled as f64 / r.rested.max(1) as f64,
            fees as f64 / (px_div * sz_div * 1e8),
        );
    }
}
