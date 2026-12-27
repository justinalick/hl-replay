//! M26: node ingest on the committed 2026 SOL fixture (tests/fixtures/node).

use std::num::NonZeroU64;

use hyperghost::node::{Checkpoint, NodeData, NodeReader, read_checkpoint_file, verified_replay};
use hyperghost::replay::ReplayConfig;
use hyperghost::sim::{SimConfig, Simulator, Tif, validate_queue_model};
use hyperghost::{Scale, Side, Sz};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const SEED: u64 = 1_260_150_000;
const END: u64 = 1_260_160_000;

fn scale() -> Scale {
    Scale::perp(2)
}

fn checkpoint(h: u64) -> Checkpoint {
    read_checkpoint_file(
        format!("{DIR}/sol_{h}_l4_checkpoint.json.gz"),
        "SOL",
        scale(),
        Some(h),
    )
    .unwrap()
}

fn data() -> NodeData {
    let base = format!("{DIR}/sol_{}_{END}", SEED + 1);
    NodeReader::new("SOL", scale())
        .read_files(
            format!("{base}_node_raw_book_diffs.jsonl.gz"),
            format!("{base}_node_fills.jsonl.gz"),
        )
        .unwrap()
}

#[test]
fn replay_matches_the_next_node_checkpoint_exactly() {
    let d = data();
    assert_eq!(d.blocks, Some((SEED + 1, END)));
    assert_eq!(d.report.blocks, 10_000);
    assert_eq!(d.report.events, 264_238);
    assert_eq!(d.report.insert_before, 16_451);
    let (seed, end) = (checkpoint(SEED), checkpoint(END));
    assert_eq!((seed.len(), end.len()), (11_891, 11_939));
    let (_, rep) = verified_replay(&d, &[seed, end], ReplayConfig::default()).unwrap();
    println!("{rep:?}");
    assert_eq!(rep.checkpoints_checked, 1);
    assert_eq!(rep.fills_unmatched, 0);
}

#[test]
fn a_wrong_checkpoint_is_fatal() {
    let d = data();
    let mut end = checkpoint(END);
    // Swap two orders of one level: same orders, wrong queue order.
    let i = end
        .bids
        .windows(2)
        .position(|w| w[0].px == w[1].px)
        .unwrap();
    end.bids.swap(i, i + 1);
    let err = verified_replay(&d, &[checkpoint(SEED), end], ReplayConfig::default()).unwrap_err();
    assert_eq!(err.check, "checkpoint");
}

/// Ground truth for the queue model on 2026 data, priority placements
/// (`insertBefore`) included: a twin of every order that traded, in its
/// exact place, fills exactly as the order did.
#[test]
fn queue_model_reproduces_every_fill_on_node_data() {
    let d = data();
    let seed = checkpoint(SEED).book(0, 0).unwrap();
    let v = validate_queue_model(&seed, &d.events).unwrap();
    println!("{v:?}");
    assert!(v.mismatches.is_empty(), "{}", v.mismatches.join("\n"));
    assert_eq!(v.mismatch_count, 0);
}

#[test]
fn simulator_runs_on_verified_node_data() {
    let d = data();
    let (window, _) = verified_replay(
        &d,
        &[checkpoint(SEED), checkpoint(END)],
        ReplayConfig::default(),
    )
    .unwrap();
    let cfg = SimConfig {
        latency: NonZeroU64::new(2).unwrap(),
        ..SimConfig::default()
    };
    let mut s = Simulator::verified(window, cfg).with_order_rules(scale());
    let mut id = None;
    while let Some(b) = s.step() {
        b.unwrap();
        if id.is_none() {
            let bid = s.book().best_bid().unwrap();
            id = Some(s.submit(Side::Bid, bid, Sz(100), Tif::Alo));
        }
    }
    let id = id.unwrap();
    println!("{:?} fills {:?}", s.order(id), s.fills());
    assert_eq!(s.anomalies(), 0);
}

/// `.zst` files are read directly: 500 synthetic block lines, compressed
/// by `zstd -19`.
#[test]
fn zst_files_decompress() {
    use std::io::BufRead;
    let r = hyperghost::node::open("tests/fixtures/blocks_500.jsonl.zst").unwrap();
    let lines: Vec<String> = r.lines().map(Result::unwrap).collect();
    assert_eq!(lines.len(), 500);
    assert_eq!(lines[499], r#"{"block_number":499,"events":[]}"#);
}

/// The fee rules run on real data: 23 taker fills in the fixture paid a
/// priority fee. A buy IOC at the best ask after every block fills at least
/// as much when it goes behind the takers only where one paid, as when it
/// goes behind them everywhere (the bound without the fills' list).
#[test]
fn priority_fees_read_from_fills_order_hypothetical_takers() {
    let d = data();
    assert_eq!(d.report.priority_fills, 23);
    assert_ne!(d.paid_taker_blocks.len(), 0);
    let run = |paid: bool| {
        let (window, _) = verified_replay(
            &d,
            &[checkpoint(SEED), checkpoint(END)],
            ReplayConfig::default(),
        )
        .unwrap();
        let mut s = Simulator::verified(window, SimConfig::default());
        if paid {
            s = s.with_paid_takers(d.paid_taker_blocks.iter().copied());
        }
        let mut filled = 0;
        let mut ids = Vec::new();
        while let Some(b) = s.step() {
            b.unwrap();
            if let Some(ask) = s.book().best_ask() {
                ids.push(s.submit(Side::Bid, ask, Sz(100), Tif::Ioc));
            }
        }
        for id in ids {
            filled += s.order(id).filled.0;
        }
        filled
    };
    let (known, bound) = (run(true), run(false));
    println!("filled with the paid list {known}, behind every taker {bound}");
    assert!(known >= bound);
    assert!(known > bound, "the paid list changes nothing on this data");
}
