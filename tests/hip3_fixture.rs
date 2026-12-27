//! M30 on real HIP-3 data: the committed xyz:GOLD node fixture
//! (`tests/fixtures/node_hip3`), replayed alone and together with the SOL
//! node fixture, with rules from saved market metadata.

use std::num::NonZeroU64;

use hyperghost::market::{Market, Markets};
use hyperghost::multi::MultiReplay;
use hyperghost::node::{self, Checkpoint, NodeData, NodeReader, read_checkpoint_file};
use hyperghost::replay::{Digest, Replay, ReplayConfig};
use hyperghost::sim::{SimConfig, Simulator, Tif};
use hyperghost::strategy::{Fees, Pnl};
use hyperghost::{Side, Sz};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

struct Coin {
    market: Market,
    data: NodeData,
    checkpoints: Vec<Checkpoint>,
}

fn load(market: Market, dir: &str, prefix: &str, seed: u64, end: u64, statuses: bool) -> Coin {
    let dir = format!("{ROOT}/tests/fixtures/{dir}");
    let ck = |h: u64| {
        read_checkpoint_file(
            format!("{dir}/{prefix}_{h}_l4_checkpoint.json.gz"),
            &market.coin,
            market.scale,
            Some(h),
        )
        .unwrap()
    };
    let base = format!("{dir}/{prefix}_{}_{end}", seed + 1);
    let mut r = NodeReader::new(&market.coin, market.scale);
    if statuses {
        r = r
            .statuses(node::open(format!("{base}_node_order_statuses.jsonl.gz")).unwrap())
            .unwrap();
    }
    let data = r
        .read_files(
            format!("{base}_node_raw_book_diffs.jsonl.gz"),
            format!("{base}_node_fills.jsonl.gz"),
        )
        .unwrap();
    let checkpoints = vec![ck(seed), ck(end)];
    Coin {
        market,
        data,
        checkpoints,
    }
}

fn markets() -> Markets {
    Markets::from_info_dir(format!("{ROOT}/tests/fixtures/markets")).unwrap()
}

fn gold() -> Coin {
    let m = markets().get("xyz:GOLD").unwrap().clone();
    load(
        m,
        "node_hip3",
        "xyzGOLD",
        1_260_580_000,
        1_260_590_000,
        true,
    )
}

fn sol() -> Coin {
    let m = markets().get("SOL").unwrap().clone();
    load(m, "node", "sol", 1_260_150_000, 1_260_160_000, false)
}

#[test]
fn gold_rebuilds_the_next_checkpoint_exactly() {
    let g = gold();
    assert!(g.market.is_hip3());
    assert_eq!(g.market.asset, 110_002);
    let (r, rep) = node::verified_replay(&g.data, &g.checkpoints, ReplayConfig::default()).unwrap();
    assert_eq!(rep.checkpoints_checked, 1);
    assert_eq!(r.report().events, g.data.events.len());
    assert!(g.data.events.len() > 30_000);
}

/// Each market's digest in a two-market replay equals the digest of the
/// same market replayed alone.
#[test]
fn sol_and_gold_together_match_each_alone() {
    let coins = [sol(), gold()];
    let mut alone = Vec::new();
    let mut parts = Vec::new();
    for c in &coins {
        let (r, _) =
            node::verified_replay(&c.data, &c.checkpoints, ReplayConfig::default()).unwrap();
        let mut replay = r.into_replay();
        let book = replay.book().clone();
        let mut d = Digest::default();
        replay
            .run(|b, blk| d.write_block(b, &c.data.events, blk, 5))
            .unwrap();
        alone.push(d);
        let cfg = ReplayConfig {
            check_heights: false,
            ..ReplayConfig::default()
        };
        parts.push((c.market.clone(), Replay::new(book, &c.data.events, cfg)));
    }
    let mut multi = MultiReplay::new(parts).unwrap();
    let mut together = [Digest::default(), Digest::default()];
    multi
        .run(|_, book, b| {
            together[b.market].write_block(book, &coins[b.market].data.events, &b.block, 5);
        })
        .unwrap();
    assert_eq!(together[0], alone[0], "SOL");
    assert_eq!(together[1], alone[1], "xyz:GOLD");
    for (i, c) in coins.iter().enumerate() {
        assert_eq!(
            multi.book_at(i).snapshot(),
            c.checkpoints[1].snapshot(),
            "{}",
            c.market.coin
        );
    }
}

#[test]
fn a_hypothetical_gold_order_runs_on_hip3_rules_and_fees() {
    let g = gold();
    let (w, _) = node::verified_replay(&g.data, &g.checkpoints, ReplayConfig::default()).unwrap();
    let cfg = SimConfig {
        latency: NonZeroU64::new(1).unwrap(),
        ..SimConfig::default()
    };
    let mut sim = Simulator::verified(w, cfg).with_order_rules(g.market.scale);
    // Under the $10 minimum: refused, as on Hyperliquid.
    let ask = sim.book().best_ask().unwrap();
    let tiny = sim.submit(Side::Bid, ask, Sz(1), Tif::Ioc);
    // 0.01 GOLD bought at the ask: a taker fill.
    let id = sim.submit(Side::Bid, ask, Sz(100), Tif::Ioc);
    while let Some(b) = sim.step() {
        b.unwrap();
    }
    assert_eq!(sim.order(tiny).filled, Sz(0));
    let o = sim.order(id);
    assert!(o.filled.0 > 0, "{o:?}");
    let base = Fees {
        maker: 0.00015,
        taker: 0.00045,
    };
    let p = Pnl::of_fills_on(sim.fills(), |i| sim.order(i).side, base, &g.market);
    // Deployer fee scale 1.0: the deployer gets half of every fee.
    assert!((p.deployer_fees * 2.0 - p.fees).abs() < 1e-9, "{p:?}");
}
