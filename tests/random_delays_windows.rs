//! Random order delays in a run cut into windows (`Simulator::suspend` and
//! `resume`, which Python's `simulate_segments` uses): the run is the one
//! over all the events at once, wherever the cuts fall. A draw depends on
//! the seed and the last block time only, so a first window without events
//! must not change what an order sent before the first block draws.

use std::num::NonZeroU64;

use hyperghost::book::Book;
use hyperghost::delays::{Action, Delays, Sample};
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{OrderId, SimConfig, SimFill, SimOrder, Simulator, Tif};
use hyperghost::strategy::{Ctx, Runner, Strategy};
use hyperghost::{Class, Event, EventKind, Px, Side, Sz};

fn n(k: u64) -> NonZeroU64 {
    NonZeroU64::new(k).unwrap()
}

const S: u64 = 1_000_000_000;
const T0: u64 = 1_700_000_000 * S;

/// Blocks one second apart from `T0`. Each adds a bid at 50 and an ask at
/// 60, then trades one lot of the oldest bid at 50 and of the oldest ask at
/// 60, so that resting orders at those prices fill as their queue goes.
fn blocks(count: u64) -> Vec<Event> {
    let mut out = Vec::new();
    let mut seq = 0;
    let mut push = |ts, oid, side, px: i64, kind, class| {
        out.push(Event {
            ts_ns: ts,
            block: None,
            seq,
            oid,
            side,
            px: Px(px),
            kind,
            class,
        });
        seq += 1;
    };
    for i in 0..count {
        let ts = T0 + i * S;
        let add = EventKind::Add {
            sz: Sz(1),
            insert_before: None,
        };
        push(ts, 1000 + 2 * i, Side::Bid, 50, add, Class::Maker);
        push(ts, 1001 + 2 * i, Side::Ask, 60, add, Class::Maker);
        if i >= 3 {
            let j = i - 3;
            let fill = EventKind::Fill {
                before: Sz(1),
                after: Sz(0),
            };
            let gone = EventKind::Remove {
                reason: hyperghost::RemoveReason::Fill,
            };
            push(ts, 1000 + 2 * j, Side::Bid, 50, fill, Class::Taker);
            push(ts, 1000 + 2 * j, Side::Bid, 50, gone, Class::Taker);
            push(ts, 1001 + 2 * j, Side::Ask, 60, fill, Class::Taker);
            push(ts, 1001 + 2 * j, Side::Ask, 60, gone, Class::Taker);
        }
    }
    out
}

/// Delays of 1 to 9 blocks that change every few seconds of the log.
fn drawn() -> Delays {
    let mut log = Vec::new();
    for i in 0..60u64 {
        for (k, action) in Action::ALL.into_iter().enumerate() {
            log.push(Sample {
                sent_ns: i * 3 * S,
                action,
                blocks: n(1 + (i * 7 + k as u64 * 3) % 9),
            });
        }
    }
    Delays::measured(log, n(5 * S), [None, None, None]).unwrap()
}

/// Quotes both sides from before the first block, and cancels, modifies and
/// crosses as the blocks go by.
#[derive(Default)]
struct Busy {
    calls: u64,
    ids: Vec<OrderId>,
}

impl Strategy for Busy {
    fn on_start(&mut self, ctx: &mut Ctx<'_, '_>) {
        self.ids
            .push(ctx.submit(Side::Bid, Px(50), Sz(2), Tif::Alo));
        self.ids
            .push(ctx.submit(Side::Ask, Px(60), Sz(2), Tif::Alo));
    }
    fn on_block(&mut self, ctx: &mut Ctx<'_, '_>) {
        self.calls += 1;
        let c = self.calls;
        let pick = self.ids[usize::try_from(c * 5).unwrap() % self.ids.len()];
        match c % 4 {
            0 => self
                .ids
                .push(ctx.submit(Side::Bid, Px(50), Sz(1 + c % 3), Tif::Alo)),
            1 => ctx.cancel(pick),
            2 => self.ids.push(ctx.modify(pick, Px(60), Sz(2))),
            _ => self
                .ids
                .push(ctx.submit(Side::Ask, Px(50), Sz(1), Tif::Gtc)),
        }
    }
}

type Outcome = (Vec<SimOrder>, Vec<SimFill>);

fn whole<S: Strategy + Default>(d: &Delays, seed: u64, ev: &[Event]) -> Outcome {
    let sim = Simulator::unverified(
        Replay::new(Book::default(), ev, ReplayConfig::default()),
        SimConfig::default(),
    )
    .with_delays(d.clone(), seed);
    let mut r = Runner::new(sim, S::default());
    r.run().unwrap();
    let (sim, _) = r.into_parts();
    (sim.orders().to_vec(), sim.fills().to_vec())
}

/// The same run with its events cut into `windows`.
fn cut<S: Strategy + Default>(d: &Delays, seed: u64, windows: &[&[Event]]) -> Outcome {
    let sim = Simulator::unverified(
        Replay::new(Book::default(), windows[0], ReplayConfig::default()),
        SimConfig::default(),
    )
    .with_delays(d.clone(), seed);
    let mut r = Runner::new(sim, S::default());
    r.run().unwrap();
    for w in &windows[1..] {
        let carry = r.suspend().ok().expect("the window is finished");
        r = Runner::resume(carry, w);
        r.run().unwrap();
    }
    let (sim, _) = r.into_parts();
    (sim.orders().to_vec(), sim.fills().to_vec())
}

/// Index of the first event of block `b` (blocks are one second apart).
fn start_of(ev: &[Event], b: u64) -> usize {
    ev.partition_point(|e| e.ts_ns < T0 + b * S)
}

/// Cut anywhere between two blocks, once or twice, also with an empty
/// window in the middle, the run is the same.
#[test]
fn a_cut_between_blocks_changes_nothing() {
    let (d, ev) = (drawn(), blocks(40));
    let mut fills = 0;
    for seed in 0..25u64 {
        let want = whole::<Busy>(&d, seed, &ev);
        fills += want.1.len();
        for a in 1..40 {
            let (i, j) = (start_of(&ev, a), start_of(&ev, (a + 7).min(40)));
            let empty: &[Event] = &[];
            assert_eq!(
                cut::<Busy>(&d, seed, &[&ev[..i], &ev[i..]]),
                want,
                "seed {seed} cut {a}"
            );
            assert_eq!(
                cut::<Busy>(&d, seed, &[&ev[..i], empty, &ev[i..j], &ev[j..]]),
                want,
                "seed {seed} cuts {a} with an empty window"
            );
        }
    }
    assert!(fills > 100, "the runs must trade: {fills} fills");
}

/// One post-only bid, sent before the first block.
#[derive(Default)]
struct OnStart;

impl Strategy for OnStart {
    fn on_start(&mut self, ctx: &mut Ctx<'_, '_>) {
        ctx.submit(Side::Bid, Px(40), Sz(1), Tif::Alo);
    }
    fn on_block(&mut self, _ctx: &mut Ctx<'_, '_>) {}
}

/// A first window with no event of the market (a quiet stretch between two
/// checkpoints) holds no block time. An order sent before the first block
/// still draws its delay at the time that block turns out to have.
#[test]
fn an_empty_first_window_changes_nothing() {
    // A delay of 2 blocks early in the log, 9 blocks late in it.
    let log = [(0, 2), (1000 * S, 9)].map(|(sent_ns, k)| Sample {
        sent_ns,
        action: Action::PostOnly,
        blocks: n(k),
    });
    let d = Delays::measured(log, n(10 * S), [Some(n(1)), None, Some(n(1))]).unwrap();
    let ev = blocks(20);
    let mut blocks = std::collections::BTreeSet::new();
    for seed in 0..40u64 {
        let (want, _) = whole::<OnStart>(&d, seed, &ev);
        assert_eq!(
            want[0].live_block + 1,
            d.draw(seed, T0, Action::PostOnly).get()
        );
        blocks.insert(want[0].live_block);
        assert_eq!(cut::<OnStart>(&d, seed, &[&[], &ev]).0, want, "seed {seed}");
        let i = start_of(&ev, 5);
        assert_eq!(
            cut::<OnStart>(&d, seed, &[&[], &[], &ev[..i], &ev[i..]]).0,
            want,
            "seed {seed}"
        );
    }
    assert_eq!(blocks.len(), 2, "both delays are drawn: {blocks:?}");
}
