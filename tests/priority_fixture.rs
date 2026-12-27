//! M33 on real data: the post-only priority rates of the committed
//! xyz:GOLD node fixture, read from the same blocks' `replica_cmds`
//! (`tests/fixtures/node_hip3`), joined to the node's book diffs.

use std::num::NonZeroU64;

use hl_replay::node::{self, NodeReader, read_checkpoint_file};
use hl_replay::priority::{self, AloRates};
use hl_replay::replay::ReplayConfig;
use hl_replay::sim::{SimConfig, Simulator, Status, Tif};
use hl_replay::{Scale, Side, Sz};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const DIR: &str = "tests/fixtures/node_hip3";
const COIN: &str = "xyz:GOLD";
/// xyz:GOLD's asset id on mainnet: 100000 + 10000 * 1 (xyz is the second
/// entry of `perpDexs`) + 3 (its index in xyz's live `meta`). The saved
/// metadata in `tests/fixtures/markets` is cut down and puts GOLD at
/// index 2, so the id is written out here.
const ASSET: u32 = 110_003;
const SEED: u64 = 1_260_580_000;
const END: u64 = 1_260_590_000;

fn rates() -> AloRates {
    let r = node::open(format!(
        "{ROOT}/{DIR}/xyzGOLD_1260580001_1260590000_replica_cmds.jsonl.gz"
    ))
    .unwrap();
    priority::read_replica(r, &[ASSET]).unwrap()
}

fn data() -> (node::NodeData, Vec<node::Checkpoint>) {
    let scale = Scale::perp(4);
    let base = format!("{ROOT}/{DIR}/xyzGOLD_{}_{END}", SEED + 1);
    let data = NodeReader::new(COIN, scale)
        .statuses(node::open(format!("{base}_node_order_statuses.jsonl.gz")).unwrap())
        .unwrap()
        .read_files(
            format!("{base}_node_raw_book_diffs.jsonl.gz"),
            format!("{base}_node_fills.jsonl.gz"),
        )
        .unwrap();
    let ck = |h: u64| {
        read_checkpoint_file(
            format!("{ROOT}/{DIR}/xyzGOLD_{h}_l4_checkpoint.json.gz"),
            COIN,
            scale,
            Some(h),
        )
        .unwrap()
    };
    (data, vec![ck(SEED), ck(END)])
}

/// Every add the node placed in front of a resting order paid a rate, and
/// paid more than the order it went in front of, where that order's rate
/// is known: Hyperliquid's sort of the 400 ms tail, seen in the data.
#[test]
fn every_priority_placement_in_the_gold_blocks_paid_more_than_what_it_jumped() {
    let rates = rates();
    assert!(rates.orders.values().any(|o| o.rate > 0));
    assert!(
        rates.orders.values().any(|o| o.modify),
        "batch modifies read"
    );
    let (data, cks) = data();
    let (r, _) = node::verified_replay(&data, &cks, ReplayConfig::default()).unwrap();
    let d = priority::distribution(r.into_replay(), &rates).unwrap();
    assert!(d.all.adds > 1_000, "{}", d.to_text());
    assert!(d.all.paid > 0);
    assert!(d.insert_before_adds > 100, "{}", d.to_text());
    assert_eq!(d.insert_before_unpaid, 0, "{}", d.to_text());
    assert_eq!(d.insert_before_unjoined, 0, "{}", d.to_text());
    assert!(d.insert_before_anchor_known > 50, "{}", d.to_text());
    assert_eq!(d.insert_before_not_outbid, 0, "{}", d.to_text());
    // Nearer the touch, more of the adds pay.
    let share = |k| {
        d.by_distance
            .iter()
            .find(|(x, _)| *x == k)
            .map(|(_, b)| b.paid_share())
    };
    let (best, far) = (
        share(priority::Distance::Best).unwrap(),
        share(priority::Distance::L10Plus).unwrap(),
    );
    assert!(best > far, "at best {best}, 10+ behind {far}");
}

/// A one-lot bid at the touch every 200 blocks: paying a rate above every
/// rate in the data means nothing passes it later and it goes ahead of at
/// least as much as an unpaid one; paying nothing, the paying adds pass it.
#[test]
fn paying_for_priority_keeps_a_probe_from_being_passed() {
    let rates = rates();
    let (data, cks) = data();
    let max = rates.orders.values().map(|o| o.rate).max().unwrap();
    let run = |own: u64| {
        let (r, _) = node::verified_replay(&data, &cks, ReplayConfig::default()).unwrap();
        let cfg = SimConfig {
            latency: NonZeroU64::MIN,
            ..SimConfig::default()
        };
        let mut sim = Simulator::verified(r, cfg).with_alo_priority(own, rates.rate_map());
        let mut ids = Vec::new();
        let mut n = 0u64;
        while let Some(b) = sim.step() {
            b.unwrap();
            n += 1;
            if n.is_multiple_of(200) {
                if let Some(&id) = ids.last() {
                    if sim.order(id).status == Status::Resting {
                        sim.cancel(id);
                    }
                }
                if let Some(bid) = sim.book().best_bid() {
                    ids.push(sim.submit(Side::Bid, bid, Sz(1), Tif::Alo));
                }
            }
        }
        let (mut jumped, mut passed) = (0, 0);
        for &id in &ids {
            if let Some((j, p)) = sim.priority_effect(id) {
                jumped += j.0;
                passed += p.0;
            }
        }
        (jumped, passed, sim.alo_priority_fees())
    };
    let (j0, p0, f0) = run(0);
    let (j1, p1, f1) = run(max + 1);
    assert_eq!((j0, f0), (0, 0));
    assert!(p0 > 0, "unpaid probes get passed");
    assert_eq!(p1, 0, "nothing outbids the top rate");
    assert!(j1 > 0 && f1 > 0);
}
