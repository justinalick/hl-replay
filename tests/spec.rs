//! Executable spec (ROADMAP.md M13): the simulator against a plain
//! reference matcher written from DESIGN.md section 7.
//!
//! Random block sequences (adds of every class, fills, fills to zero and
//! their removal, resizes, owner and match-time cancels, blocks split into
//! several batches) run through both, with random hypothetical post-only,
//! GTC and IOC orders, cancels and modifies between blocks, at latency 1 to
//! 3 and under both cancel timings. After every block the two must agree on
//! the historical book, every hypothetical order's state, every fill, every
//! queue position and the anomaly count.
//!
//! `scripts/spec_mutants.sh` seeds bugs into the engine's priority and
//! queue handling and checks that this test fails on each.
//!
//! Not modeled here: post-only priority fees (the 400 ms window after a
//! fee-free order rests, `insertBefore` adds, known rates, takers after
//! the fee launch). Every generated add has no `insertBefore` and every
//! block time is before the launch. Targeted tests in `src/sim.rs` and
//! `tests/audit_0_5_4.rs` cover those rules, and the script's
//! `tests/spec/priority-mutants/` check that they catch a broken rule.

#[path = "spec/reference.rs"]
mod reference;

use std::num::NonZeroU64;

use hyperghost::book::{Book, Snapshot};
use hyperghost::delays::Delays;
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{CancelTiming, OrderId, SimConfig, SimFill, Simulator, Status, Tif};
use hyperghost::{Class, Event, EventKind, Px, RemoveReason, Side, Sz};
use proptest::prelude::*;
use reference::Reference;

/// One historical change, with picks resolved against the live orders when
/// the events are built.
#[derive(Clone, Debug)]
enum HistOp {
    Add {
        bid: bool,
        px: i64,
        sz: u64,
    },
    Fill {
        pick: usize,
        pct: u64,
    },
    /// A fill to zero, then the removal of the filled order.
    FillOut {
        pick: usize,
    },
    /// Removal as a fill, of an order that still has size.
    RemoveFilled {
        pick: usize,
    },
    Resize {
        pick: usize,
        pct: u64,
    },
    Cancel {
        pick: usize,
    },
    SystemCancel {
        pick: usize,
    },
    /// A match-time skip: a trade on an order while an earlier order at its
    /// level still rests, then the matching engine cancels the earlier one.
    Skip {
        pick: usize,
        pct: u64,
    },
}

#[derive(Clone, Debug)]
enum HypOp {
    Submit {
        bid: bool,
        px: i64,
        sz: u64,
        tif: u8,
    },
    Cancel {
        pick: usize,
    },
    Modify {
        pick: usize,
        px: i64,
        sz: u64,
    },
}

#[derive(Clone, Debug)]
struct BlockSpec {
    /// One or two batches; each a list of (class, op), sorted by class.
    batches: Vec<Vec<(u8, HistOp)>>,
    /// Hypothetical actions submitted after the block.
    after: Vec<HypOp>,
}

#[derive(Clone, Debug)]
struct Case {
    /// Of a cancel, a post-only order and a taker.
    latency: [u64; 3],
    /// Give the latency as `Delays`, else as the one constant.
    delays: bool,
    after_takers: bool,
    impact: bool,
    before_first: Vec<HypOp>,
    blocks: Vec<BlockSpec>,
}

fn hist_op() -> impl Strategy<Value = HistOp> {
    let pick = any::<usize>();
    prop_oneof![
        6 => (any::<bool>(), 0i64..4, 1u64..20).prop_map(|(bid, px, sz)| HistOp::Add { bid, px, sz }),
        3 => (pick, 0u64..100).prop_map(|(pick, pct)| HistOp::Fill { pick, pct }),
        2 => pick.prop_map(|pick| HistOp::FillOut { pick }),
        1 => pick.prop_map(|pick| HistOp::RemoveFilled { pick }),
        1 => (pick, 0u64..100).prop_map(|(pick, pct)| HistOp::Resize { pick, pct }),
        3 => pick.prop_map(|pick| HistOp::Cancel { pick }),
        1 => pick.prop_map(|pick| HistOp::SystemCancel { pick }),
        4 => (pick, 0u64..100).prop_map(|(pick, pct)| HistOp::Skip { pick, pct }),
    ]
}

fn hyp_op() -> impl Strategy<Value = HypOp> {
    prop_oneof![
        4 => (any::<bool>(), 0i64..6, 1u64..30, 0u8..3).prop_map(|(bid, px, sz, tif)| HypOp::Submit { bid, px, sz, tif }),
        2 => any::<usize>().prop_map(|pick| HypOp::Cancel { pick }),
        2 => (any::<usize>(), 0i64..6, 1u64..30).prop_map(|(pick, px, sz)| HypOp::Modify { pick, px, sz }),
    ]
}

fn batch() -> impl Strategy<Value = Vec<(u8, HistOp)>> {
    prop::collection::vec((0u8..4, hist_op()), 0..8).prop_map(|mut ops| {
        ops.sort_by_key(|(c, _)| *c);
        ops
    })
}

fn block() -> impl Strategy<Value = BlockSpec> {
    (
        prop::collection::vec(batch(), 1..3),
        prop::collection::vec(hyp_op(), 0..3),
    )
        .prop_map(|(batches, after)| BlockSpec { batches, after })
}

fn case() -> impl Strategy<Value = Case> {
    (
        prop_oneof![
            (1u64..4).prop_map(|k| ([k; 3], false)),
            prop::array::uniform3(1u64..5).prop_map(|k| (k, true)),
        ],
        any::<bool>(),
        any::<bool>(),
        prop::collection::vec(hyp_op(), 0..4),
        prop::collection::vec(block(), 1..40),
    )
        .prop_map(
            |((latency, delays), after_takers, impact, before_first, blocks)| Case {
                latency,
                delays,
                after_takers,
                impact,
                before_first,
                blocks,
            },
        )
}

const CLASSES: [Class; 4] = [Class::Lead, Class::Maker, Class::Cancel, Class::Taker];

/// Builds valid events from ops against a shadow book.
#[derive(Default)]
struct Builder {
    live: Vec<(u64, Side, Px, u64)>,
    next_oid: u64,
    seq: u64,
    events: Vec<Event>,
}

impl Builder {
    fn push(&mut self, ts: u64, class: Class, o: (u64, Side, Px, u64), kind: EventKind) {
        self.events.push(Event {
            ts_ns: ts,
            block: None,
            seq: self.seq,
            oid: o.0,
            side: o.1,
            px: o.2,
            kind,
            class,
        });
        self.seq += 1;
    }

    fn op(&mut self, ts: u64, class: Class, op: &HistOp) {
        if let HistOp::Add { bid, px, sz } = *op {
            // Bids at 97..=100, asks at 99..=102: few levels, so hypothetical
            // orders share them, and the book can cross.
            let (side, px) = if bid {
                (Side::Bid, 97 + px)
            } else {
                (Side::Ask, 99 + px)
            };
            self.next_oid += 1;
            let o = (self.next_oid, side, Px(px), sz);
            self.live.push(o);
            self.push(
                ts,
                class,
                o,
                EventKind::Add {
                    sz: Sz(sz),
                    insert_before: None,
                },
            );
            return;
        }
        if self.live.is_empty() {
            return;
        }
        let n = self.live.len();
        let remove = |b: &mut Self, i: usize, reason| {
            let o = b.live.remove(i);
            b.push(ts, class, o, EventKind::Remove { reason });
        };
        match *op {
            HistOp::Add { .. } => unreachable!(),
            HistOp::Fill { pick, pct } | HistOp::Resize { pick, pct } => {
                let i = pick % n;
                let before = self.live[i].3;
                let after = before * pct / 100;
                self.live[i].3 = after;
                let (before, after) = (Sz(before), Sz(after));
                let kind = if matches!(op, HistOp::Fill { .. }) {
                    EventKind::Fill { before, after }
                } else {
                    EventKind::Resize { before, after }
                };
                self.push(ts, class, self.live[i], kind);
            }
            HistOp::FillOut { pick } => {
                let i = pick % n;
                let before = Sz(self.live[i].3);
                self.live[i].3 = 0;
                self.push(
                    ts,
                    class,
                    self.live[i],
                    EventKind::Fill {
                        before,
                        after: Sz(0),
                    },
                );
                remove(self, i, RemoveReason::Fill);
            }
            HistOp::RemoveFilled { pick } => remove(self, pick % n, RemoveReason::Fill),
            HistOp::Cancel { pick } => remove(self, pick % n, RemoveReason::Cancel),
            HistOp::SystemCancel { pick } => remove(self, pick % n, RemoveReason::SystemCancel(3)),
            HistOp::Skip { pick, pct } => {
                let i = pick % n;
                let (_, side, px, before) = self.live[i];
                let Some(j) = self.live[..i].iter().position(|o| o.1 == side && o.2 == px) else {
                    return;
                };
                let after = before * pct / 100;
                self.live[i].3 = after;
                self.push(
                    ts,
                    class,
                    self.live[i],
                    EventKind::Fill {
                        before: Sz(before),
                        after: Sz(after),
                    },
                );
                remove(self, j, RemoveReason::SystemCancel(3));
            }
        }
    }

    /// Events of one block; `None` if the block came out empty.
    fn block(&mut self, ts: u64, spec: &BlockSpec) -> Option<std::ops::Range<usize>> {
        let start = self.events.len();
        for batch in &spec.batches {
            for (c, op) in batch {
                self.op(ts, CLASSES[*c as usize], op);
            }
        }
        (self.events.len() > start).then_some(start..self.events.len())
    }
}

fn hyp(sim: &mut Simulator<'_>, r: &mut Reference, op: &HypOp) {
    match *op {
        HypOp::Submit { bid, px, sz, tif } => {
            let side = if bid { Side::Bid } else { Side::Ask };
            let tif = [Tif::Alo, Tif::Gtc, Tif::Ioc][tif as usize];
            let (a, b) = (
                sim.submit(side, Px(96 + px), Sz(sz), tif),
                r.submit(side, Px(96 + px), Sz(sz), tif),
            );
            assert_eq!(a, b);
        }
        HypOp::Cancel { pick } if !r.orders.is_empty() => {
            let id = OrderId(u32::try_from(pick % r.orders.len()).unwrap());
            sim.cancel(id);
            r.cancel(id);
        }
        HypOp::Modify { pick, px, sz } if !r.orders.is_empty() => {
            let id = OrderId(u32::try_from(pick % r.orders.len()).unwrap());
            let (a, b) = (
                sim.modify(id, Px(96 + px), Sz(sz)),
                r.modify(id, Px(96 + px), Sz(sz)),
            );
            assert_eq!(a, b);
        }
        HypOp::Cancel { .. } | HypOp::Modify { .. } => {}
    }
}

fn reference_snapshot(r: &Reference) -> Snapshot {
    let mut snap = Snapshot::default();
    for (side, px, q) in r.levels() {
        let q = q.into_iter().map(|(oid, sz)| (oid, Sz(sz))).collect();
        match side {
            Side::Bid => snap.bids.push((px, q)),
            Side::Ask => snap.asks.push((px, q)),
        }
    }
    snap
}

fn sorted(fills: &[SimFill]) -> Vec<(u32, u64, u64, i64, u64, bool)> {
    let mut v: Vec<_> = fills
        .iter()
        .map(|f| {
            let maker = f.liquidity == hyperghost::sim::Liquidity::Maker;
            (f.id.0, f.block, f.ts_ns, f.px.0, f.sz.0, maker)
        })
        .collect();
    v.sort_unstable();
    v
}

fn check(case: &Case) -> Result<reference::Coverage, TestCaseError> {
    // Build every block's events first: the replay borrows the slice.
    let mut b = Builder::default();
    let mut blocks = Vec::new();
    for (i, spec) in case.blocks.iter().enumerate() {
        let ts = 1_000_000 * (i as u64 + 1);
        if let Some(range) = b.block(ts, spec) {
            blocks.push((range, spec));
        }
    }
    let events = b.events;
    let timing = if case.after_takers {
        CancelTiming::AfterTakers
    } else {
        CancelTiming::BeforeTakers
    };
    let cfg = SimConfig {
        // Not used once `with_delays` is called: a value no case draws.
        latency: NonZeroU64::new(if case.delays { 9 } else { case.latency[0] }).unwrap(),
        cancel_timing: timing,
        impact: case.impact,
    };
    let mut sim = Simulator::unverified(
        Replay::new(Book::default(), &events, ReplayConfig::default()),
        cfg,
    );
    if case.delays {
        let [c, a, t] = case.latency.map(|k| NonZeroU64::new(k).unwrap());
        sim = sim.with_delays(Delays::fixed(c, a, t), 0);
    }
    let mut r = Reference::new(case.latency, timing, case.impact);
    for op in &case.before_first {
        hyp(&mut sim, &mut r, op);
    }
    for (range, spec) in blocks {
        let block = sim.step().expect("a block is left").expect("valid events");
        prop_assert_eq!(block.start..block.end, range.clone());
        r.run_block(&events[range]);
        let at = block.index;

        let (got, want) = (sim.book().snapshot(), reference_snapshot(&r));
        prop_assert!(
            got.diff(&want).is_none(),
            "block {}: book: {}",
            at,
            got.diff(&want).unwrap()
        );
        let mut want = r.orders.clone();
        for o in want.iter_mut().filter(|_| case.delays) {
            // The arrival block does not show before the order is there.
            if o.status == Status::Pending {
                o.live_block = u64::MAX;
            }
        }
        prop_assert_eq!(sim.orders(), &want[..], "block {}: orders", at);
        prop_assert_eq!(sorted(sim.fills()), sorted(&r.fills), "block {}: fills", at);
        for i in 0..r.orders.len() {
            let id = OrderId(u32::try_from(i).unwrap());
            let got = sim.queue_position(id).map(|q| (q.ahead, q.remaining));
            prop_assert_eq!(
                got,
                r.queue_position(id),
                "block {}: queue of order {}",
                at,
                i
            );
        }
        prop_assert_eq!(sim.anomalies(), r.anomalies, "block {}: anomalies", at);

        for op in &spec.after {
            hyp(&mut sim, &mut r, op);
        }
    }
    prop_assert!(sim.step().is_none());
    Ok(r.cov)
}

proptest! {
    // 512 cases by default; PROPTEST_CASES raises it for a longer run.
    #![proptest_config(ProptestConfig {
        cases: std::env::var("PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(512),
        ..ProptestConfig::default()
    })]

    #[test]
    fn engine_matches_the_reference_matcher(case in case()) {
        check(&case)?;
    }
}

/// The random inputs reach every rule of the spec: a rule no case reaches
/// is a rule the proptest does not check.
#[test]
fn the_cases_reach_every_rule() {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::{Config, TestRng, TestRunner};

    let mut runner = TestRunner::new_with_rng(
        Config::default(),
        TestRng::deterministic_rng(Config::default().rng_algorithm),
    );
    let mut total = reference::Coverage::default();
    for _ in 0..512 {
        let case = case().new_tree(&mut runner).unwrap().current();
        let c = check(&case).unwrap();
        macro_rules! add { ($($f:ident),*) => { $(total.$f += c.$f;)* } }
        add!(
            split_blocks,
            queue_fills,
            through_fills,
            crossing_taker_fills,
            owed_released,
            anomalies,
            taker_fills,
            rejected,
            expired,
            rested_gtc,
            modified,
            not_modified,
            canceled,
            cancel_missed,
            impact_takes,
            shared_flow,
            depleted_fills
        );
    }
    println!("{total:#?}");
    let c = total;
    for (name, n) in [
        ("split blocks", c.split_blocks),
        ("queue fills", c.queue_fills),
        ("trade-through fills", c.through_fills),
        ("crossing taker fills", c.crossing_taker_fills),
        ("owed size released", c.owed_released),
        ("anomalies", c.anomalies),
        ("taker fills", c.taker_fills),
        ("rejected post-only", c.rejected),
        ("expired IOC", c.expired),
        ("rested GTC", c.rested_gtc),
        ("modifies", c.modified),
        ("modifies of a non-resting order", c.not_modified),
        ("cancels", c.canceled),
        ("missed cancels", c.cancel_missed),
        ("impact: hypothetical takes", c.impact_takes),
        (
            "impact: historical fills of depleted orders",
            c.depleted_fills,
        ),
        ("impact: flow shared between orders", c.shared_flow),
    ] {
        assert!(n >= 10, "{name}: only {n} in 512 cases");
    }
}
