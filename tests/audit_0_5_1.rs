//! Failing tests from the independent audit of 0.5.1 (label `audit-0.5.1`).
//! Each test is `#[ignore]`d so CI stays green; run them with
//! `cargo test --release --test audit_0_5_1 -- --ignored`. Each one
//! names the issue it reproduces; the fix should un-ignore it.

use hl_replay::book::Book;
use hl_replay::event::{Class, Event, EventKind};
use hl_replay::node::{
    Checkpoint, NodeData, NodeReader, read_checkpoint, read_checkpoint_file, verified_replay,
};
use hl_replay::replay::ReplayConfig;
use hl_replay::sim::{ALO_PRIORITY_WINDOW_NS, Queue};
use hl_replay::snapshot::{At, book_at, write_l4};
use hl_replay::{Px, Scale, Side, Sz};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const SEED: u64 = 1_260_150_000;
const MID: u64 = 1_260_155_000;
const END: u64 = 1_260_160_000;

fn ev(ts: u64, oid: u64, sz: u64, insert_before: Option<u64>) -> Event {
    Event {
        ts_ns: ts,
        block: None,
        seq: oid,
        oid,
        side: Side::Bid,
        px: Px(100),
        kind: EventKind::Add {
            sz: Sz(sz),
            insert_before,
        },
        class: Class::Maker,
    }
}

/// Issue: the 0.5.1 priority-window fix (a14b74e) reasons backwards.
///
/// Hyperliquid's rule (docs, "ALO priority"): the tail of a level made of
/// orders placed in the last 400 ms is sorted by priority rate, highest
/// first; a new order goes in front of the first order in that tail with a
/// lower rate (that order is its `insertBefore` anchor).
///
/// Our simulated order rests at `t` and pays nothing. B rests 10 ms later,
/// D 20 ms later, both behind us, neither with `insertBefore`. At 100 ms a
/// fee-paying add C goes in front of D, not of B. B is 90 ms old, inside
/// the window, so C skipped it only because B's rate is at least C's,
/// which is above zero: B paid too, and its add carries no `insertBefore`
/// only because nothing in the real queue had a lower rate. Both B and C
/// outrank our zero-fee order, which is inside its window, so both go
/// ahead of it: A + B + C = 2 + 3 + 4.
///
/// 0.5.1 keeps both behind us (ahead = 2). 0.5.0 put C ahead and missed B
/// (ahead = 6). The 0.5.1 comment ("B was older than its window") cannot
/// hold: anything behind our order is newer than it, so while our window
/// is open, so is B's.
#[test]
#[ignore = "audit-0.5.1: priority window fix reasons backwards"]
fn a_priority_add_that_skips_a_young_order_behind_us_still_outranks_us() {
    let t = 1_000_000_000;
    let mut book = Book::default();
    book.apply(&ev(t - 50, 1, 2, None)).unwrap(); // A, ahead of us
    let mut q = Queue::join_back(&book, Side::Bid, Px(100), Sz(1)).placed_without_fee(t);
    let flow = [
        ev(t + 10_000_000, 2, 3, None),     // B, behind us
        ev(t + 20_000_000, 3, 3, None),     // D, behind B
        ev(t + 100_000_000, 4, 4, Some(3)), // C, pays, goes in front of D
    ];
    for e in &flow {
        assert!(
            e.ts_ns < t + ALO_PRIORITY_WINDOW_NS,
            "all inside our window"
        );
        q.on_event(&book, e);
        book.apply(e).unwrap();
    }
    assert_eq!(
        q.ahead(),
        Sz(9),
        "B and C both paid more than our zero fee inside our window"
    );
}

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

/// A checkpoint at `MID`, written from the verified replay the way
/// `hl-replay` writes one, and read back.
fn mid_checkpoint(d: &NodeData) -> Checkpoint {
    let (w, _) = verified_replay(
        d,
        &[checkpoint(SEED), checkpoint(END)],
        ReplayConfig::default(),
    )
    .unwrap();
    let (book, _) = book_at(w, At::Block(MID)).unwrap();
    let mut buf = Vec::new();
    write_l4(&mut buf, &book, "SOL", scale()).unwrap();
    read_checkpoint(&buf[..], "SOL", scale(), Some(MID)).unwrap()
}

/// Issue: `verified_replay` returns a replay of every block read, but only
/// checks the book up to the last checkpoint inside the data. Blocks after
/// it are replayed unchecked, and nothing in the result says so.
///
/// Here the two orders of one level that arrive together in a block after
/// `MID` are swapped: a wrong queue order, which the end checkpoint
/// catches. Given only the checkpoints up to `MID` (as a user with one
/// checkpoint mid-way through their hourly files has, or Python's
/// `load_node` without `to_block`), the same corrupted data comes back Ok,
/// with `checkpoints_checked == 1`, and its replay covers every block to
/// `END`.
#[test]
#[ignore = "audit-0.5.1: blocks after the last checkpoint are replayed unverified"]
fn blocks_after_the_last_checkpoint_are_not_called_verified() {
    let mut d = data();
    let mid = mid_checkpoint(&d);
    let end = checkpoint(END);
    let at_end: std::collections::HashSet<u64> =
        end.bids.iter().chain(&end.asks).map(|o| o.oid).collect();
    // Two plain adds in a row, same block after MID, same side and price,
    // neither later named as an insertBefore anchor, both still resting at
    // END.
    let anchors: std::collections::HashSet<u64> = d
        .events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::Add { insert_before, .. } => insert_before,
            _ => None,
        })
        .collect();
    let plain = |e: &Event| {
        matches!(
            e.kind,
            EventKind::Add {
                insert_before: None,
                ..
            }
        ) && !anchors.contains(&e.oid)
            && at_end.contains(&e.oid)
    };
    let i = (0..d.events.len() - 1)
        .find(|&i| {
            let (a, b) = (&d.events[i], &d.events[i + 1]);
            a.block.is_some_and(|h| h > MID)
                && a.block == b.block
                && a.side == b.side
                && a.px == b.px
                && plain(a)
                && plain(b)
        })
        .expect("two adjacent adds at one level after MID");
    let (sa, sb) = (d.events[i].seq, d.events[i + 1].seq);
    d.events.swap(i, i + 1);
    d.events[i].seq = sa;
    d.events[i + 1].seq = sb;

    // The corruption is real: the end checkpoint sees it.
    assert!(
        verified_replay(
            &d,
            &[checkpoint(SEED), mid.clone(), end],
            ReplayConfig::default()
        )
        .is_err()
    );

    // Without the end checkpoint, the corrupted tail must not come back
    // as verified: either an error, or a replay that stops at MID.
    match verified_replay(&d, &[checkpoint(SEED), mid], ReplayConfig::default()) {
        Err(_) => {}
        Ok((w, rep)) => {
            let last = w.into_replay().events().last().and_then(|e| e.block);
            assert!(
                last.is_some_and(|b| b <= MID),
                "checked {} checkpoint(s) up to {MID}, but the verified replay runs to {last:?}",
                rep.checkpoints_checked
            );
        }
    }
}
