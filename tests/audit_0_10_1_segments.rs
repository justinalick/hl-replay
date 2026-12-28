//! Audit of main after 0.10.1, segments area: segmented replay, extract,
//! hftbacktest export and own-order replay. The cut-inside-a-block tests
//! failed before the fix in the same commit; tests named `checked_*`
//! record what was verified and found correct.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

use std::num::NonZeroU64;

use hyperghost::hftbacktest::{Converter, HbtEvent, flags};
use hyperghost::node::{self, Checkpoint, NodeData, NodeReader, read_checkpoint_file};
use hyperghost::priority;
use hyperghost::replay::{Block, Replay, ReplayConfig};
use hyperghost::sim::{CancelTiming, Flow, OrderId, SimConfig, Simulator, Status, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Scale, Side, Sz};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

// ---------------------------------------------------------------- fixtures

fn sol() -> (NodeData, Vec<Checkpoint>) {
    let scale = Scale::perp(2);
    let dir = format!("{ROOT}/tests/fixtures/node");
    let base = format!("{dir}/sol_1260150001_1260160000");
    let data = NodeReader::new("SOL", scale)
        .read_files(
            format!("{base}_node_raw_book_diffs.jsonl.gz"),
            format!("{base}_node_fills.jsonl.gz"),
        )
        .unwrap();
    let ck = |h: u64| {
        read_checkpoint_file(
            format!("{dir}/sol_{h}_l4_checkpoint.json.gz"),
            "SOL",
            scale,
            Some(h),
        )
        .unwrap()
    };
    (data, vec![ck(1_260_150_000), ck(1_260_160_000)])
}

const GOLD: &str = "tests/fixtures/node_hip3/xyzGOLD_1260580001_1260590000";

fn gold_reader() -> NodeReader {
    NodeReader::new("xyz:GOLD", Scale::perp(4))
        .statuses(node::open(format!("{ROOT}/{GOLD}_node_order_statuses.jsonl.gz")).unwrap())
        .unwrap()
}

fn gold() -> (NodeData, Vec<Checkpoint>) {
    let scale = Scale::perp(4);
    let data = gold_reader()
        .read_files(
            format!("{ROOT}/{GOLD}_node_raw_book_diffs.jsonl.gz"),
            format!("{ROOT}/{GOLD}_node_fills.jsonl.gz"),
        )
        .unwrap();
    let ck = |h: u64| {
        read_checkpoint_file(
            format!("{ROOT}/tests/fixtures/node_hip3/xyzGOLD_{h}_l4_checkpoint.json.gz"),
            "xyz:GOLD",
            scale,
            Some(h),
        )
        .unwrap()
    };
    (data, vec![ck(1_260_580_000), ck(1_260_590_000)])
}

fn seed_of(data: &NodeData, cks: &[Checkpoint]) -> Book {
    let (r, _) = node::verified_replay(data, cks, ReplayConfig::default()).unwrap();
    let replay = r.into_replay();
    assert_eq!(replay.events().len(), data.events.len(), "all verified");
    replay.book().clone()
}

fn node_cfg() -> ReplayConfig {
    ReplayConfig {
        check_heights: false,
        ..ReplayConfig::default()
    }
}

// ---------------------------------------------------------------- strategy

/// A deterministic quoter that uses every action the simulator has. Its
/// state lives outside the simulator, as a strategy's does.
#[derive(Default)]
struct Quoter {
    ids: Vec<OrderId>,
    /// Submit post-only orders every this many blocks.
    alo_every: u64,
}

impl Quoter {
    fn act(&mut self, s: &mut Simulator<'_>) {
        let n = s.replay().blocks_done();
        let (bid, ask) = (s.book().best_bid(), s.book().best_ask());
        let every = self.alo_every.max(1);
        if n % every == 0 {
            if let Some(b) = bid {
                self.ids.push(s.submit(Side::Bid, b, Sz(150), Tif::Alo));
            }
            if let Some(a) = ask {
                self.ids.push(s.submit(Side::Ask, a, Sz(150), Tif::Alo));
            }
        }
        if n % 11 == 3 {
            if let Some(a) = ask {
                self.ids.push(s.submit(Side::Bid, a, Sz(400), Tif::Gtc));
            }
        }
        if n % 13 == 5 {
            if let Some(b) = bid {
                self.ids.push(s.submit(Side::Ask, b, Sz(300), Tif::Ioc));
            }
        }
        if n % 17 == 7 {
            // Cancel the oldest order still open.
            let open = self
                .ids
                .iter()
                .copied()
                .find(|&id| matches!(s.order(id).status, Status::Resting | Status::Pending));
            if let Some(id) = open {
                s.cancel(id);
            }
        }
        if n % 19 == 9 {
            // Move the newest resting order to the second level of its side.
            let newest = self
                .ids
                .iter()
                .rev()
                .copied()
                .find(|&id| s.order(id).status == Status::Resting);
            if let Some(id) = newest {
                let side = s.order(id).side;
                let px = s.book().levels_best_first(side).nth(1).map(|(px, _)| px);
                if let Some(px) = px {
                    self.ids.push(s.modify(id, px, Sz(120)));
                }
            }
        }
    }
}

/// Everything a run shows.
#[derive(Debug, PartialEq)]
struct Outcome {
    blocks: Vec<(u64, u64, Option<u64>, usize, u32)>,
    fills: Vec<hyperghost::sim::SimFill>,
    orders: Vec<hyperghost::sim::SimOrder>,
    queues: Vec<Option<(u64, u64)>>,
    effects: Vec<Option<(u64, u64)>>,
    open: Vec<OrderId>,
    anomalies: u64,
    fees: u128,
    book: hyperghost::Snapshot,
}

fn outcome(s: &Simulator<'_>, blocks: Vec<(u64, u64, Option<u64>, usize, u32)>) -> Outcome {
    let n = u32::try_from(s.orders().len()).unwrap();
    Outcome {
        blocks,
        fills: s.fills().to_vec(),
        orders: s.orders().to_vec(),
        queues: (0..n)
            .map(|i| {
                s.queue_position(OrderId(i))
                    .map(|q| (q.ahead.0, q.remaining.0))
            })
            .collect(),
        effects: (0..n)
            .map(|i| s.priority_effect(OrderId(i)).map(|(j, p)| (j.0, p.0)))
            .collect(),
        open: s.open_orders().collect(),
        anomalies: s.anomalies(),
        fees: s.alo_priority_fees(),
        book: s.book().snapshot(),
    }
}

fn shape(b: &Block) -> (u64, u64, Option<u64>, usize, u32) {
    (b.index, b.ts_ns, b.height, b.end - b.start, b.batches)
}

#[derive(Clone)]
struct Setup {
    cfg: SimConfig,
    /// `Some`: block times where a taker paid.
    paid: Option<Vec<u64>>,
    all_paid: bool,
    prio: Option<(u64, rustc_hash::FxHashMap<u64, u64>)>,
    alo_every: u64,
}

fn build<'a>(seed: &Book, events: &'a [Event], set: &Setup, paid_now: bool) -> Simulator<'a> {
    let mut s = Simulator::unverified(Replay::new(seed.clone(), events, node_cfg()), set.cfg);
    if let (Some(p), true) = (&set.paid, paid_now) {
        s = s.with_paid_takers(p.iter().copied());
    }
    if set.all_paid {
        s = s.assume_window_adds_paid();
    }
    if let Some((own, rates)) = &set.prio {
        s = s.with_alo_priority(*own, rates.clone());
    }
    s
}

fn run_whole(seed: &Book, events: &[Event], set: &Setup) -> (Outcome, Vec<usize>) {
    let mut s = build(seed, events, set, true);
    let mut q = Quoter {
        alo_every: set.alo_every,
        ..Quoter::default()
    };
    let (mut blocks, mut ends) = (Vec::new(), Vec::new());
    q.act(&mut s);
    while let Some(b) = s.step() {
        let b = b.unwrap();
        blocks.push(shape(&b));
        ends.push(b.end);
        q.act(&mut s);
    }
    (outcome(&s, blocks), ends)
}

/// The same run over the windows `cuts` bound (event indices, ascending;
/// a repeated index is an empty window). The paid-taker list is handed over
/// window by window, as `simulate_segments` does.
fn run_cut(seed: &Book, events: &[Event], set: &Setup, cuts: &[usize]) -> Outcome {
    let mut bounds = vec![0];
    bounds.extend_from_slice(cuts);
    bounds.push(events.len());
    let paid_in = |w: &[Event]| -> Vec<u64> {
        let Some(p) = &set.paid else {
            return Vec::new();
        };
        let (Some(a), Some(b)) = (w.first(), w.last()) else {
            return Vec::new();
        };
        p.iter()
            .copied()
            .filter(|t| (a.ts_ns..=b.ts_ns).contains(t))
            .collect()
    };
    let mut q = Quoter {
        alo_every: set.alo_every,
        ..Quoter::default()
    };
    let mut blocks = Vec::new();
    let first = &events[bounds[0]..bounds[1]];
    let mut s = Simulator::unverified(Replay::new(seed.clone(), first, node_cfg()), set.cfg);
    if set.paid.is_some() {
        s = s.with_paid_takers(paid_in(first));
    }
    if set.all_paid {
        s = s.assume_window_adds_paid();
    }
    if let Some((own, rates)) = &set.prio {
        s = s.with_alo_priority(*own, rates.clone());
    }
    q.act(&mut s);
    for w in bounds.windows(2).skip(1) {
        while let Some(b) = s.step() {
            blocks.push(shape(&b.unwrap()));
            q.act(&mut s);
        }
        let mut c = s.suspend().expect("window finished");
        let next = &events[w[0]..w[1]];
        if set.paid.is_some() {
            c.add_paid_takers(paid_in(next));
        }
        s = Simulator::resume(c, next);
    }
    while let Some(b) = s.step() {
        blocks.push(shape(&b.unwrap()));
        q.act(&mut s);
    }
    outcome(&s, blocks)
}

fn assert_same(whole: &Outcome, cut: &Outcome, what: &str) {
    assert_eq!(whole.blocks.len(), cut.blocks.len(), "{what}: block count");
    if let Some(i) = (0..whole.blocks.len()).find(|&i| whole.blocks[i] != cut.blocks[i]) {
        panic!(
            "{what}: block {i} differs: whole {:?}, cut {:?}",
            whole.blocks[i], cut.blocks[i]
        );
    }
    assert_eq!(whole.fills.len(), cut.fills.len(), "{what}: fill count");
    if let Some(i) = (0..whole.fills.len()).find(|&i| whole.fills[i] != cut.fills[i]) {
        panic!(
            "{what}: fill {i} differs: whole {:?}, cut {:?}",
            whole.fills[i], cut.fills[i]
        );
    }
    assert_eq!(whole.orders, cut.orders, "{what}: orders");
    assert_eq!(whole.queues, cut.queues, "{what}: queue positions");
    assert_eq!(whole.effects, cut.effects, "{what}: priority effects");
    assert_eq!(whole.open, cut.open, "{what}: open orders");
    assert_eq!(whole.anomalies, cut.anomalies, "{what}: anomalies");
    assert_eq!(whole.fees, cut.fees, "{what}: placement fees");
    assert!(whole.book == cut.book, "{what}: final book");
}

fn setups(paid: &[u64]) -> Vec<(&'static str, Setup)> {
    let cfg = |latency: u64, cancel_timing, impact| SimConfig {
        latency: NonZeroU64::new(latency).unwrap(),
        cancel_timing,
        flow: Flow::Shared,
        impact,
    };
    vec![
        (
            "latency 2, paid list",
            Setup {
                cfg: cfg(2, CancelTiming::BeforeTakers, false),
                paid: Some(paid.to_vec()),
                all_paid: false,
                prio: None,
                alo_every: 7,
            },
        ),
        (
            "latency 1, impact, after takers, no paid list, pessimistic window",
            Setup {
                cfg: cfg(1, CancelTiming::AfterTakers, true),
                paid: None,
                all_paid: true,
                prio: None,
                alo_every: 3,
            },
        ),
        (
            "latency 3, impact, paid list",
            Setup {
                cfg: cfg(3, CancelTiming::BeforeTakers, true),
                paid: Some(paid.to_vec()),
                all_paid: false,
                prio: None,
                alo_every: 5,
            },
        ),
    ]
}

// ------------------------------------------------------- 1. segmented replay

/// CHECKED: on SOL node data (2,138 multi-batch blocks, fee-paying takers,
/// `insertBefore` adds) a run cut at EVERY block boundary, and one cut at a
/// few boundaries with empty windows in between, equals the whole run.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "minutes in a debug build: run with --release"
)]
fn checked_sol_cut_at_every_block_boundary_equals_the_whole_run() {
    let (data, cks) = sol();
    let seed = seed_of(&data, &cks);
    let ev = &data.events;
    for (name, set) in setups(&data.paid_taker_blocks) {
        let (whole, ends) = run_whole(&seed, ev, &set);
        assert!(whole.fills.len() > 50, "{name}: the quoter trades");
        assert!(
            whole.blocks.iter().filter(|b| b.4 > 1).count() > 1000,
            "multi-batch blocks"
        );
        let every: Vec<usize> = ends[..ends.len() - 1].to_vec();
        assert_same(&whole, &run_cut(&seed, ev, &set, &every), name);
        // A few windows, with empty ones at the start, between and at the end.
        let n = ends.len();
        let few = [
            0,
            0,
            ends[0],
            ends[n / 7],
            ends[n / 7],
            ends[n / 2],
            ends[n / 2 + 1],
            ends[n - 2],
            ev.len(),
            ev.len(),
        ];
        assert_same(&whole, &run_cut(&seed, ev, &set, &few), name);
    }
}

/// CHECKED: the same on xyz:GOLD with order statuses and the post-only
/// priority rates read from `replica_cmds` (the `young` deque, `behind`
/// lists and priority windows cross every boundary).
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "minutes in a debug build: run with --release"
)]
fn checked_gold_with_priority_rates_cut_at_every_block_equals_the_whole_run() {
    let (data, cks) = gold();
    let seed = seed_of(&data, &cks);
    let r = node::open(format!("{ROOT}/{GOLD}_replica_cmds.jsonl.gz")).unwrap();
    let rates = priority::read_replica(r, &[110_003]).unwrap();
    let mut paid: Vec<u64> = rates.orders.values().map(|o| o.rate).collect();
    paid.sort_unstable();
    let median = paid[paid.len() / 2].max(1);
    let max = *paid.last().unwrap();
    for own in [0, median, max + 1] {
        let set = Setup {
            cfg: SimConfig {
                latency: NonZeroU64::new(2).unwrap(),
                ..SimConfig::default()
            },
            paid: Some(data.paid_taker_blocks.clone()),
            all_paid: false,
            prio: Some((own, rates.rate_map())),
            alo_every: 2,
        };
        let (whole, ends) = run_whole(&seed, &data.events, &set);
        let touched: u64 = whole.effects.iter().flatten().map(|e| e.0 + e.1).sum();
        assert!(touched > 0, "own rate {own}: priority moved something");
        let every: Vec<usize> = ends[..ends.len() - 1].to_vec();
        let cut = run_cut(&seed, &data.events, &set, &every);
        assert_same(&whole, &cut, &format!("own rate {own}"));
    }
}

fn hand(ts: u64, oid: u64, side: Side, px: i64, kind: EventKind, class: Class, seq: u64) -> Event {
    Event {
        ts_ns: ts,
        block: None,
        seq,
        oid,
        side,
        px: Px(px),
        kind,
        class,
    }
}

/// One block (time 20) of two batches: a taker fills and removes the ask
/// at 101, then a maker adds an ask at 102.
fn two_batch_block() -> Vec<Event> {
    let add = |sz| EventKind::Add {
        sz: Sz(sz),
        insert_before: None,
    };
    vec![
        hand(10, 1, Side::Ask, 101, add(5), Class::Maker, 0),
        hand(
            20,
            1,
            Side::Ask,
            101,
            EventKind::Fill {
                before: Sz(5),
                after: Sz(0),
            },
            Class::Taker,
            1,
        ),
        hand(
            20,
            1,
            Side::Ask,
            101,
            EventKind::Remove {
                reason: RemoveReason::Fill,
            },
            Class::Taker,
            2,
        ),
        hand(20, 2, Side::Ask, 102, add(5), Class::Maker, 3),
        hand(30, 3, Side::Ask, 103, add(5), Class::Maker, 4),
    ]
}

/// `Replay::suspend` / `resume` promise "exactly what one replay
/// over both windows' events would" do, with no condition on where the
/// windows meet. Cut between the two batches of one block, the block
/// becomes two blocks: the block count and every later block index shift.
#[test]
fn a_cut_between_two_batches_of_a_block_makes_two_blocks() {
    let ev = two_batch_block();
    let mut whole = Replay::new(Book::default(), &ev, ReplayConfig::default());
    let mut want = Vec::new();
    while let Some(b) = whole.step() {
        let b = b.unwrap();
        want.push((b.index, b.ts_ns, b.batches));
    }
    assert_eq!(want, [(0, 10, 1), (1, 20, 2), (2, 30, 1)]);

    let (a, b) = ev.split_at(3); // between the batches of the block at 20
    let mut got = Vec::new();
    let mut r = Replay::new(Book::default(), a, ReplayConfig::default());
    while let Some(b) = r.step() {
        let b = b.unwrap();
        got.push((b.index, b.ts_ns, b.batches));
    }
    let mut r = Replay::resume(r.suspend().unwrap(), b);
    let mut err = None;
    while let Some(b) = r.step() {
        match b {
            Ok(b) => got.push((b.index, b.ts_ns, b.batches)),
            Err(e) => err = Some(e),
        }
    }
    // Either the same blocks, or a refusal to resume inside a block.
    assert!(
        got == want || err.is_some(),
        "a cut inside the block at time 20 gave blocks {got:?}, one replay gives {want:?}, \
         and nothing reported the cut"
    );
}

/// The consequence in the simulator: an IOC due in the two-batch
/// block joins its last batch, after the taker that emptied the level, and
/// expires. With the events cut between the batches, the first window's
/// part looks like a whole block, the IOC runs in it ahead of that taker
/// and fills 5 lots that one simulation never fills.
#[test]
fn a_cut_inside_a_block_changes_fills() {
    let ev = two_batch_block();
    let run = |cut: Option<usize>| {
        let cfg = SimConfig::default();
        let first = &ev[..cut.unwrap_or(ev.len())];
        let mut s = Simulator::unverified(
            Replay::new(Book::default(), first, ReplayConfig::default()),
            cfg,
        );
        s.step().unwrap().unwrap(); // block 0: the ask at 101 rests
        let id = s.submit(Side::Bid, Px(101), Sz(5), Tif::Ioc); // due in block 1
        while let Some(b) = s.step() {
            b.unwrap();
        }
        if let Some(c) = cut {
            s = Simulator::resume(s.suspend().unwrap(), &ev[c..]);
            while let Some(b) = s.step() {
                b.map_err(|e| e.to_string())?;
            }
        }
        Ok::<_, String>((
            s.order(id).status,
            s.order(id).filled,
            s.replay().blocks_done(),
        ))
    };
    let whole = run(None).unwrap();
    assert_eq!(whole, (Status::Expired, Sz(0), 3));
    assert_eq!(run(Some(1)).unwrap(), whole, "cut at a block boundary");
    assert_eq!(run(Some(4)).unwrap(), whole, "cut at a block boundary");
    // Cut between the batches of block 1: refused, not replayed as two
    // blocks with the IOC ahead of the taker.
    let err = run(Some(3)).unwrap_err();
    assert!(err.contains("gap"), "{err}");
}

/// CHECKED: a window whose first event is earlier than the last block of
/// the window before, or far later, gives the gap one replay gives.
#[test]
fn checked_gaps_at_a_window_boundary_are_the_gaps_of_one_replay() {
    let add = |ts: u64, oid: u64| {
        hand(
            ts,
            oid,
            Side::Bid,
            100,
            EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
            Class::Maker,
            oid,
        )
    };
    let ev = [add(20, 1), add(10, 2), add(20_000_000_000, 3)];
    let cfg = ReplayConfig {
        fail_on_gap: false,
        ..ReplayConfig::default()
    };
    let mut whole = Replay::new(Book::default(), &ev, cfg);
    whole.run(|_, _| {}).unwrap();
    assert_eq!(whole.gaps().len(), 2);
    for cut in 0..=ev.len() {
        let mut r = Replay::new(Book::default(), &ev[..cut], cfg);
        r.run(|_, _| {}).unwrap();
        let mut r = Replay::resume(r.suspend().unwrap(), &ev[cut..]);
        r.run(|_, _| {}).unwrap();
        assert_eq!(r.gaps(), whole.gaps(), "cut {cut}");
        assert_eq!(r.blocks_done(), 3);
    }
    // And with fail_on_gap the error is the same one.
    let mut r = Replay::new(Book::default(), &ev[..1], ReplayConfig::default());
    r.run(|_, _| {}).unwrap();
    let mut r = Replay::resume(r.suspend().unwrap(), &ev[1..]);
    let mut w = Replay::new(Book::default(), &ev, ReplayConfig::default());
    assert_eq!(r.run(|_, _| {}), w.run(|_, _| {}));
}

/// CHECKED: reading node files one block range at a time gives the events
/// one read gives (classes, `insertBefore`, fill joins and the paid-taker
/// list do not depend on where a window starts), with and without order
/// statuses. `seq` is compared apart.
#[test]
fn checked_node_windows_read_apart_hold_the_events_of_one_read() {
    type Read = Box<dyn Fn(Option<u64>, Option<u64>) -> NodeData>;
    let sol_read: Read = Box::new(|from, to| {
        let base = format!("{ROOT}/tests/fixtures/node/sol_1260150001_1260160000");
        NodeReader::new("SOL", Scale::perp(2))
            .blocks(from, to)
            .read_files(
                format!("{base}_node_raw_book_diffs.jsonl.gz"),
                format!("{base}_node_fills.jsonl.gz"),
            )
            .unwrap()
    });
    let gold_read: Read = Box::new(|from, to| {
        gold_reader()
            .blocks(from, to)
            .read_files(
                format!("{ROOT}/{GOLD}_node_raw_book_diffs.jsonl.gz"),
                format!("{ROOT}/{GOLD}_node_fills.jsonl.gz"),
            )
            .unwrap()
    });
    for (name, read, first) in [
        ("SOL", sol_read, 1_260_150_001u64),
        ("GOLD", gold_read, 1_260_580_001u64),
    ] {
        let whole = read(None, None);
        let last = first + 9_999;
        // Uneven windows, some one block long.
        let mut starts = vec![first];
        let mut at = first;
        for step in [1u64, 1, 37, 1_250, 1, 2_003, 499, 3_000, 2, 1_777] {
            at += step;
            starts.push(at);
        }
        let mut events: Vec<Event> = Vec::new();
        let mut paid: Vec<u64> = Vec::new();
        let mut seq_breaks = 0;
        for (i, &from) in starts.iter().enumerate() {
            let to = starts.get(i + 1).map_or(last, |n| n - 1);
            let part = read(Some(from), Some(to));
            if let (Some(a), Some(b)) = (events.last(), part.events.first()) {
                seq_breaks += usize::from(b.seq != a.seq + 1);
            }
            events.extend(part.events);
            paid.extend(part.paid_taker_blocks);
        }
        assert_eq!(events.len(), whole.events.len(), "{name}: event count");
        let strip = |e: &Event| Event { seq: 0, ..*e };
        if let Some(i) = (0..events.len()).find(|&i| strip(&events[i]) != strip(&whole.events[i])) {
            panic!(
                "{name}: event {i} differs: windows {:?}, one read {:?}",
                events[i], whole.events[i]
            );
        }
        assert_eq!(paid, whole.paid_taker_blocks, "{name}: paid takers");
        println!("{name}: {seq_breaks} windows restart `seq`");
    }
}

// ------------------------------------------------------- 3. hftbacktest feed

/// Rebuild an L3 book from the feed and check every record against it.
fn check_feed(recs: &[HbtEvent], end: &Book, scale: Scale, name: &str) {
    use std::collections::HashMap;
    let px_div = 10f64.powi(i32::try_from(scale.px_decimals).unwrap());
    let sz_div = 10f64.powi(i32::try_from(scale.sz_decimals).unwrap());
    let lots = |q: f64| (q * sz_div).round() as u64;
    let ticks = |p: f64| (p * px_div).round() as i64;
    let mut book: HashMap<u64, (u64, i64, u64)> = HashMap::new();
    let mut last = (i64::MIN, i64::MIN);
    for (i, r) in recs.iter().enumerate() {
        assert!(
            r.exch_ts >= last.0 && r.local_ts >= last.1,
            "{name}: clock at {i}"
        );
        last = (r.exch_ts, r.local_ts);
        assert_eq!(
            r.ev & (flags::EXCH_EVENT | flags::LOCAL_EVENT),
            flags::EXCH_EVENT | flags::LOCAL_EVENT
        );
        let side = r.ev & (flags::BUY_EVENT | flags::SELL_EVENT);
        assert!(side == flags::BUY_EVENT || side == flags::SELL_EVENT);
        let code = r.ev & 0xff;
        // Exact scaling: the float is the nearest to ticks / divisor.
        assert_eq!(r.px.to_bits(), (ticks(r.px) as f64 / px_div).to_bits());
        assert_eq!(r.qty.to_bits(), (lots(r.qty) as f64 / sz_div).to_bits());
        match code {
            flags::ADD_ORDER_EVENT => {
                let old = book.insert(r.order_id, (side, ticks(r.px), lots(r.qty)));
                assert!(old.is_none(), "{name}: record {i} adds a resting order");
            }
            flags::FILL_EVENT => {
                let o = book.get(&r.order_id).unwrap_or_else(|| {
                    panic!("{name}: record {i} fills an order the feed does not hold")
                });
                assert_eq!((o.0, o.1), (side, ticks(r.px)), "{name}: fill {i} side/px");
                assert!(
                    lots(r.qty) > 0 && lots(r.qty) <= o.2,
                    "{name}: fill {i} size"
                );
            }
            flags::MODIFY_ORDER_EVENT => {
                let o = book
                    .get_mut(&r.order_id)
                    .unwrap_or_else(|| panic!("{name}: record {i} modifies an unknown order"));
                assert_eq!((o.0, o.1), (side, ticks(r.px)), "{name}: modify {i}");
                assert!(lots(r.qty) > 0, "{name}: modify {i} to zero");
                o.2 = lots(r.qty);
            }
            flags::CANCEL_ORDER_EVENT => {
                let o = book.remove(&r.order_id);
                assert!(o.is_some(), "{name}: record {i} cancels an unknown order");
            }
            other => panic!("{name}: record {i} has code {other}"),
        }
    }
    assert_eq!(book.len(), end.len(), "{name}: orders left in the feed");
    for (oid, (side, px, sz)) in &book {
        let (s, p, z) = end.order(*oid).expect("in the replayed book");
        let want = if s == Side::Bid {
            flags::BUY_EVENT
        } else {
            flags::SELL_EVENT
        };
        assert_eq!((*side, *px, *sz), (want, p.0, z.0), "{name}: order {oid}");
    }
}

/// CHECKED: on both node fixtures the feed rebuilds the replayed book
/// (every modify, cancel and fill names an order the feed holds, with its
/// side and price; clocks never go back; prices and sizes are the exact
/// decimals), and a feed converted one block at a time equals one
/// converted in one go.
#[test]
fn checked_hftbacktest_feed_rebuilds_the_book_and_pieces_equal_one_go() {
    for (name, (data, cks), scale) in [
        ("SOL", sol(), Scale::perp(2)),
        ("GOLD", gold(), Scale::perp(4)),
    ] {
        let seed = seed_of(&data, &cks);
        let mut end = seed.clone();
        for e in &data.events {
            end.apply(e).unwrap();
        }
        let mut one = Vec::new();
        let mut c = Converter::new(&seed, scale, 250);
        c.push_checked(&data.events, &mut one).unwrap();
        let report = c.finish(&mut one);
        assert_eq!(report.records, one.len());
        assert_eq!(report.seeded_orders, seed.len());
        check_feed(&one, &end, scale, name);

        let mut pieces = Vec::new();
        let mut c = Converter::new(&seed, scale, 250);
        let mut r = Replay::new(seed.clone(), &data.events, node_cfg());
        // An empty first window, then one block at a time, each checked
        // to start from the book the feed so far ends with.
        c.push_checked(&[], &mut pieces).unwrap();
        let mut bk = seed.clone();
        while let Some(b) = r.step() {
            let b = b.unwrap();
            if b.index % 97 == 0 {
                c.continue_from(&bk)
                    .unwrap_or_else(|d| panic!("{name}: block {}: {d}", b.index));
            }
            c.push_checked(&data.events[b.start..b.end], &mut pieces)
                .unwrap();
            for e in &data.events[b.start..b.end] {
                bk.apply(e).unwrap();
            }
        }
        let report2 = c.finish(&mut pieces);
        assert_eq!(report, report2, "{name}: reports");
        assert_eq!(one.len(), pieces.len(), "{name}: record count");
        if let Some(i) = (0..one.len()).find(|&i| one[i] != pieces[i]) {
            panic!(
                "{name}: record {i}: one go {:?}, pieces {:?}",
                one[i], pieces[i]
            );
        }
    }
}

// ------------------------------------------------------- 4. own orders

/// CHECKED: on SOL, every oid given is either compared or counted under one
/// reason, a twin at k = 1 lands in its order's block, and no twin of an
/// order that was canceled inside the data outlives that cancel.
#[test]
fn checked_own_orders_account_for_every_oid() {
    use hyperghost::own::{OwnConfig, own_orders_unverified};
    use std::collections::{HashMap, HashSet};
    let (data, cks) = sol();
    let seed = seed_of(&data, &cks);
    let mut oids: HashSet<u64> = data
        .events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::Add { .. }))
        .map(|e| e.oid)
        .step_by(97)
        .collect();
    // Some resting at the start, and one that is nowhere.
    let side_orders = seed
        .levels_best_first(Side::Bid)
        .take(3)
        .flat_map(|(px, _)| seed.level_orders(Side::Bid, px))
        .map(|(o, _)| o)
        .collect::<Vec<_>>();
    oids.extend(side_orders);
    oids.insert(u64::MAX - 5);
    let rep = own_orders_unverified(
        &seed,
        &data.events,
        node_cfg(),
        Scale::perp(2),
        &oids,
        &HashMap::new(),
        None,
        Some(&data.paid_taker_blocks),
        OwnConfig { max_k: 3 },
    )
    .unwrap();
    let excluded: usize = rep.excluded.values().sum();
    assert_eq!(rep.given, oids.len());
    assert_eq!(rep.compared + excluded, rep.given, "{:?}", rep.excluded);
    assert_eq!(rep.compared, rep.orders.len());
    assert!(rep.compared > 500, "compared {}", rep.compared);
    let n_blocks = {
        let mut r = Replay::new(seed.clone(), &data.events, node_cfg());
        r.run(|_, _| {}).unwrap()
    };
    let mut sum_real = 0.0;
    for o in &rep.orders {
        assert_eq!(o.twins.len(), 3);
        for (i, t) in o.twins.iter().enumerate() {
            assert_eq!(t.k, i as u64 + 1);
            assert_eq!(t.live_block, o.add_block + i as u64, "oid {}", o.oid);
            assert!(t.live_block < n_blocks);
            assert!(t.filled <= o.sz + 1e-9, "twin of {} overfilled", o.oid);
            if let Some(f) = t.first_fill_block {
                assert!(f >= t.live_block);
            }
        }
        assert!(o.filled <= o.sz + 1e-9);
        assert!(o.exact_filled <= o.sz + 1e-9);
        if o.fate == "canceled" {
            assert_ne!(
                o.twins[0].status, "Resting",
                "the k = 1 twin of canceled order {} still rests",
                o.oid
            );
            assert_ne!(o.twins[0].status, "Pending");
        }
        sum_real += o.filled;
    }
    assert!((sum_real - rep.real_filled).abs() < 1e-6);
    for (k, s) in rep.by_k.iter().enumerate() {
        assert_eq!(s.k, k as u64 + 1);
        assert_eq!(s.orders, rep.compared);
        assert_eq!(
            s.both_filled + s.real_only + s.twin_only + s.neither,
            s.orders
        );
        assert!((s.real_filled - rep.real_filled).abs() < 1e-6);
    }
}

/// CHECKED: with send times two blocks before each add, the measured lag is
/// 2 (1 where two blocks share a time), the twin at k lands `k` blocks
/// after the send, and an order with no send time is left out by name.
#[test]
fn checked_own_orders_with_send_times_land_k_blocks_after_the_send() {
    use hyperghost::own::{OwnConfig, Sent, own_orders_unverified, reason};
    use std::collections::{HashMap, HashSet};
    let (data, cks) = sol();
    let seed = seed_of(&data, &cks);
    let mut ts = Vec::new();
    let mut block_of_add: HashMap<u64, usize> = HashMap::new();
    let mut r = Replay::new(seed.clone(), &data.events, node_cfg());
    while let Some(b) = r.step() {
        let b = b.unwrap();
        for e in &data.events[b.start..b.end] {
            if matches!(e.kind, EventKind::Add { .. }) {
                block_of_add.entry(e.oid).or_insert(ts.len());
            }
        }
        ts.push(b.ts_ns);
    }
    let oids: HashSet<u64> = data
        .events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::Add { .. }))
        .map(|e| e.oid)
        .step_by(211)
        .collect();
    let mut sent: HashMap<u64, Sent> = HashMap::new();
    let mut without = 0;
    for (n, &o) in oids.iter().enumerate() {
        let b = block_of_add[&o];
        if n % 10 == 0 || b < 2 {
            without += 1;
            continue;
        }
        sent.insert(
            o,
            Sent {
                place_ns: ts[b - 2],
                cancel_ns: None,
            },
        );
    }
    let rep = own_orders_unverified(
        &seed,
        &data.events,
        node_cfg(),
        Scale::perp(2),
        &oids,
        &sent,
        None,
        Some(&data.paid_taker_blocks),
        OwnConfig { max_k: 3 },
    )
    .unwrap();
    assert!(rep.send_times);
    let excluded: usize = rep.excluded.values().sum();
    assert_eq!(rep.compared + excluded, rep.given, "{:?}", rep.excluded);
    // Orders left out of the send log are set apart under their own reason
    // (until 0.11.0 they were counted as "send time does not fit").
    assert!(
        rep.excluded[reason::NO_SEND_TIME] >= 1 && rep.excluded[reason::NO_SEND_TIME] <= without
    );
    assert!(!rep.excluded.contains_key(reason::BAD_SEND_TIME));
    assert!(rep.compared > 200, "compared {}", rep.compared);
    assert!(
        rep.lag_blocks.keys().all(|&l| l == 1 || l == 2),
        "{:?}",
        rep.lag_blocks
    );
    assert!(
        rep.lag_blocks[&2] * 10 > rep.compared * 9,
        "{:?}",
        rep.lag_blocks
    );
    for o in &rep.orders {
        let lag = o.lag_blocks.expect("a compared order has a lag");
        for t in &o.twins {
            assert_eq!(t.live_block + lag, o.add_block + t.k, "oid {}", o.oid);
        }
    }
}

/// `Ctx::events` is the prefix of the current window: after
/// `Runner::resume` it restarts, so a strategy that reads it (here: act
/// once 6 events have been applied) decides differently than in one run.
/// The docs said "applied so far" without that limit until this audit.
#[test]
fn ctx_events_restarts_at_each_window() {
    use hyperghost::strategy::{Ctx, Runner, Strategy};
    #[derive(Default)]
    struct AfterSix {
        seen: Vec<usize>,
        id: Option<OrderId>,
    }
    impl Strategy for AfterSix {
        fn on_block(&mut self, ctx: &mut Ctx<'_, '_>) {
            self.seen.push(ctx.events().len());
            if self.id.is_none() && ctx.events().len() >= 6 {
                self.id = Some(ctx.submit(Side::Bid, Px(90), Sz(1), Tif::Alo));
            }
        }
    }
    let add = |ts: u64, oid: u64| {
        hand(
            ts,
            oid,
            Side::Bid,
            100,
            EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
            Class::Maker,
            oid,
        )
    };
    let ev: Vec<Event> = (1..=8).map(|i| add(i * 10, i)).collect();
    let new = |e| {
        Simulator::unverified(
            Replay::new(Book::default(), e, ReplayConfig::default()),
            SimConfig::default(),
        )
    };
    let mut whole = Runner::new(new(&ev[..]), AfterSix::default());
    whole.run().unwrap();
    let mut a = Runner::new(new(&ev[..4]), AfterSix::default());
    a.run().unwrap();
    let mut b = Runner::resume(a.suspend().ok().unwrap(), &ev[4..]);
    b.run().unwrap();
    // Documented on `Ctx::events` and `Runner::resume`: the prefix is the
    // current window's, since earlier windows are no longer in memory.
    assert_eq!(whole.strategy().seen, [1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(b.strategy().seen, [1, 2, 3, 4, 1, 2, 3, 4]);
}
