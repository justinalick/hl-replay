//! M33 on real data: the post-only priority rates of the committed
//! xyz:GOLD node fixture, read from the same blocks' `replica_cmds`
//! (`tests/fixtures/node_hip3`), joined to the node's book diffs.

use std::num::NonZeroU64;

use hyperghost::fidelity::{self, HoldoutOpts};
use hyperghost::node::{self, NodeReader, read_checkpoint_file};
use hyperghost::priority::{self, AloRates};
use hyperghost::replay::ReplayConfig;
use hyperghost::sim::{SimConfig, Simulator, Status, Tif};
use hyperghost::{EventKind, Scale, Side, Sz};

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

/// The simulator's rule for placing a paying order, given each real paying
/// order at the moment it arrived, against where the node put it.
#[test]
fn the_placement_rule_puts_real_paying_orders_where_the_node_did() {
    let rates = rates();
    let (data, cks) = data();
    let (r, _) = node::verified_replay(&data, &cks, ReplayConfig::default()).unwrap();
    let p = priority::check_placements(r.into_replay(), &rates).unwrap();
    assert!(p.jumped > 300, "{p:?}");
    assert_eq!(p.unpaid_jumped, 0, "{p:?}");
    // The two misses are one block: the node treats an order of 399.67 ms
    // as too old to go ahead of, as it would counting whole milliseconds.
    assert_eq!((p.exact, p.exact_uncut), (p.paid, p.paid - 2), "{p:?}");
}

/// Real orders that paid to go ahead, hidden, with twins that pay the same
/// (docs/fidelity-paid.md). Placed as the simulator places any new order,
/// a twin stands where the real order stood or behind it, never ahead; one
/// that pays nothing stands behind far more.
#[test]
fn twins_that_pay_what_the_real_order_paid_stand_where_it_stood() {
    let rates = rates();
    let (data, cks) = data();
    let paid_takers = data.paid_taker_blocks.clone();
    let (r, _) = node::verified_replay(&data, &cks, ReplayConfig::default()).unwrap();
    let replay = r.into_replay();
    let (start, events) = (replay.book().clone(), replay.events());
    let jumped: Vec<u64> = {
        let all = fidelity::candidates_paid(events, false, &rates).eligible;
        let before = fidelity::candidates_with(events, false).eligible;
        assert_eq!(all.len() - before.len(), 364);
        let before: std::collections::HashSet<_> = before.into_iter().collect();
        all.into_iter().filter(|o| !before.contains(o)).collect()
    };
    assert!(events.iter().any(|e| e.oid == jumped[0]
        && matches!(
            e.kind,
            EventKind::Add {
                insert_before: Some(_),
                ..
            }
        )));
    let run = |twin_rate| {
        let opts = HoldoutOpts {
            paid_takers: Some(paid_takers.clone()),
            alo_rates: Some(std::sync::Arc::new(rates.rate_map())),
            twin_rate,
            replay: replay.config(),
            ..HoldoutOpts::default()
        };
        let hs = fidelity::holdout_with(&start, events, &jumped, &opts).unwrap();
        let (mut same, mut ahead, mut behind) = (0, 0, 0);
        for h in &hs {
            match h.twin_ahead_end_of_block.cmp(&h.ahead_end_of_block) {
                std::cmp::Ordering::Equal => same += 1,
                std::cmp::Ordering::Less => ahead += 1,
                std::cmp::Ordering::Greater => behind += 1,
            }
        }
        (same, ahead, behind)
    };
    let (same, ahead, behind) = run(None);
    assert_eq!((ahead, same + behind), (0, 364), "{same} {behind}");
    assert!(same >= 330, "{same}");
    let (same0, _, behind0) = run(Some(0));
    assert!(same0 < 40 && behind0 > 320, "{same0} {behind0}");
}

/// The two bounds of in-block placement with real rates: every twin pays
/// what its order paid, placed last in its block (the default) or first.
/// First never leaves a twin with more ahead of it or less filled.
#[test]
fn first_in_block_with_real_rates_never_stands_behind_the_default() {
    let rates = rates();
    let (data, cks) = data();
    let paid_takers = data.paid_taker_blocks.clone();
    let (r, _) = node::verified_replay(&data, &cks, ReplayConfig::default()).unwrap();
    let replay = r.into_replay();
    let (start, events) = (replay.book().clone(), replay.events());
    let all = fidelity::candidates_paid(events, false, &rates).eligible;
    let run = |first_in_block| {
        let opts = HoldoutOpts {
            first_in_block,
            paid_takers: Some(paid_takers.clone()),
            alo_rates: Some(std::sync::Arc::new(rates.rate_map())),
            replay: replay.config(),
            ..HoldoutOpts::default()
        };
        fidelity::holdout_with(&start, events, &all, &opts).unwrap()
    };
    let (last, first) = (run(false), run(true));
    assert_eq!(last.len(), first.len());
    let (mut moved, mut more) = (0, 0);
    for (l, f) in last.iter().zip(&first) {
        assert_eq!((l.oid, l.excluded), (f.oid, f.excluded));
        if let (Some(a), Some(b)) = (l.twin_ahead_end_of_block, f.twin_ahead_end_of_block) {
            assert!(b <= a, "oid {}: {b:?} > {a:?}", l.oid);
            moved += u32::from(b < a);
        }
        assert!(f.twin_filled >= l.twin_filled, "oid {}", l.oid);
        more += u32::from(f.twin_filled > l.twin_filled);
    }
    assert!(
        moved > 0,
        "the fixture has blocks with several post-only adds"
    );
    eprintln!(
        "{} orders, {moved} stand ahead, {more} fill more",
        last.len()
    );
}

#[test]
fn expiring_a_canceled_order_does_not_age_its_replacement() {
    use hyperghost::replay::Replay;
    use hyperghost::{Book, Class, Event, Px, RemoveReason};

    let bid = Event {
        ts_ns: 1_000_000_000,
        block: None,
        seq: 1,
        oid: 1,
        side: Side::Bid,
        px: Px(100),
        class: Class::Maker,
        kind: EventKind::Add {
            sz: Sz(1),
            insert_before: None,
        },
    };
    let cancel = Event {
        ts_ns: 1_050_000_000,
        seq: 2,
        class: Class::Cancel,
        kind: EventKind::Remove {
            reason: RemoveReason::Cancel,
        },
        ..bid
    };
    let replace = Event {
        ts_ns: 1_300_000_000,
        seq: 3,
        ..bid
    };
    let paid = Event {
        ts_ns: 1_500_000_000,
        seq: 4,
        oid: 2,
        kind: EventKind::Add {
            sz: Sz(1),
            insert_before: Some(1),
        },
        ..bid
    };
    let events = [bid, cancel, replace, paid];
    let mut rates = AloRates::default();
    rates.orders.insert(
        2,
        priority::AloOrder {
            asset: 5,
            side: Side::Bid,
            ts_ns: paid.ts_ns,
            px: 100.0,
            sz: 1.0,
            rate: 100,
            modify: false,
        },
    );
    let replay = Replay::new(Book::default(), &events, ReplayConfig::default());
    let p = priority::check_placements(replay, &rates).unwrap();
    assert_eq!((p.paid, p.jumped, p.jumped_exact), (1, 1, 1));
    assert_eq!((p.too_far_back, p.stopped_by_age), (0, 0));
}
