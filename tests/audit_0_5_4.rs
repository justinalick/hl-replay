//! Independent review of 0.5.4 (main 8bbfec8, 2026-12-18): tests for the
//! findings filed as issues with label `audit-0.5.4`. A test that shows a
//! bug still present is `#[ignore]`d with its issue, so CI stays green;
//! run them with `cargo test --test audit_0_5_4 -- --ignored`.

use std::fs;
use std::path::PathBuf;

use hl_replay::live::{Live, LiveConfig};
use hl_replay::node::read_checkpoint_file;
use hl_replay::sim::Tif;
use hl_replay::{Px, Scale, Side, Sz};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const SEED: u64 = 1_260_150_000;
const END: u64 = 1_260_160_000;

/// An empty node data directory with the seed checkpoint: enough for
/// `Live::open` and `place_order`.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("hl-replay-audit-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for s in ["raw_book_diffs", "fills"] {
            fs::create_dir_all(root.join(format!("node_{s}_by_block/hourly/20261216"))).unwrap();
        }
        let ck = root.join("checkpoints");
        fs::create_dir_all(&ck).unwrap();
        fs::copy(
            format!("{DIR}/sol_{SEED}_l4_checkpoint.json.gz"),
            ck.join(format!("sol_{SEED}_l4_checkpoint.json.gz")),
        )
        .unwrap();
        Self(root)
    }

    fn live(&self) -> Live {
        Live::open(LiveConfig::new(
            &self.0,
            self.0.join("checkpoints"),
            &[("SOL", Scale::perp(2))],
        ))
        .unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Live mode takes orders Hyperliquid rejects. The offline simulator
/// rejects them with `with_order_rules` (always on in Python's
/// `simulate`), but `Live::place_order` checks only that the size is
/// above zero: 0.01 SOL at $54 (a $0.54 order, under the $10 minimum),
/// a price of zero, and a 6-significant-figure price all go through and
/// can rest and fill.
#[test]
#[ignore = "audit-0.5.4: live mode skips Hyperliquid's order rules"]
fn live_rejects_orders_hyperliquid_rejects() {
    let d = Dir::new("rules");
    let mut live = d.live();
    let s = Scale::perp(2); // SOL: 4 price decimals, 2 size decimals
    let bad = [
        (Px(538_620), Sz(1), "a $0.54 order, under the $10 minimum"),
        (Px(0), Sz(100), "a zero price"),
        (Px(538_621), Sz(100), "53.8621: six significant figures"),
    ];
    for (px, sz, what) in bad {
        assert!(
            s.check_order(px, sz).is_err(),
            "the rule itself rejects {what}"
        );
        assert!(
            live.place_order("SOL", Side::Bid, px, sz, Tif::Alo, 1)
                .is_err(),
            "live accepted {what}"
        );
    }
}

/// Pins the node-fixture numbers the README and docs/correctness.md quote
/// for the end checkpoint (11,939 orders in 9,255 levels). Only the order
/// count was asserted anywhere before.
#[test]
fn node_checkpoint_numbers_the_docs_quote() {
    let ck = read_checkpoint_file(
        format!("{DIR}/sol_{END}_l4_checkpoint.json.gz"),
        "SOL",
        Scale::perp(2),
        Some(END),
    )
    .unwrap();
    assert_eq!(ck.len(), 11_939);
    let snap = ck.snapshot();
    let levels = snap.bids.len() + snap.asks.len();
    assert_eq!(levels, 9_255, "README: queue order in all 9,255 levels");
}

/// `Simulator::with_alo_priority` says "equal rates keep time order": a
/// hypothetical order paying the same rate as a young order ahead of it
/// does not jump it. No test pinned this: changing `>= own` to `> own` in
/// `outbid` left the whole suite green (manual mutant, 2026-12-18).
#[test]
fn an_equal_rate_does_not_jump_a_young_order() {
    use std::num::NonZeroU64;

    use hl_replay::book::Book;
    use hl_replay::replay::{Replay, ReplayConfig};
    use hl_replay::sim::{CancelTiming, SimConfig, Simulator};
    use hl_replay::{Class, Event, EventKind};
    use rustc_hash::FxHashMap;

    let t = 1_000_000_000;
    let add = |seq: u64, ts: u64, oid: u64, side: Side, px: i64, sz: u64| Event {
        ts_ns: ts,
        block: None,
        seq,
        oid,
        side,
        px: Px(px),
        kind: EventKind::Add {
            sz: Sz(sz),
            insert_before: None,
        },
        class: Class::Maker,
    };
    let ev = [
        add(0, t - 1_000_000_000, 1, Side::Bid, 100, 2), // old
        add(1, t, 2, Side::Bid, 100, 3),                 // young, pays 10
        add(2, t + 100_000_000, 9, Side::Ask, 200, 1),   // our order lands here
    ];
    let rates: FxHashMap<u64, u64> = [(2, 10)].into_iter().collect();
    let run = |own: u64| {
        let r = Replay::new(Book::default(), &ev, ReplayConfig::default());
        let cfg = SimConfig {
            latency: NonZeroU64::MIN,
            cancel_timing: CancelTiming::BeforeTakers,
            impact: false,
        };
        let mut s = Simulator::unverified(r, cfg).with_alo_priority(own, rates.clone());
        s.step().unwrap().unwrap();
        s.step().unwrap().unwrap();
        let id = s.submit(Side::Bid, Px(100), Sz(1), Tif::Alo);
        while s.step().is_some() {}
        (
            s.queue_position(id).unwrap().ahead,
            s.priority_effect(id).unwrap().0,
        )
    };
    assert_eq!(
        run(10),
        (Sz(2 + 3), Sz(0)),
        "equal rate: stays behind the older order"
    );
    assert_eq!(run(11), (Sz(2), Sz(3)), "higher rate: goes ahead of it");
}
