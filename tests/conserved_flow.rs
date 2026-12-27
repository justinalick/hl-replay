//! A hypothetical order does not lose the flow a held-out order loses
//! (`docs/fidelity.md`, "Why the held-out test is a floor").
//!
//! The held-out test hides a real order `X` and asks a twin to predict its
//! fills. Hiding `X` also removes every trade that hit it, so the twin can
//! only fill on what went past `X`. A hypothetical order is a different
//! case: it was never there, so the takers that would have hit it traded
//! with the orders behind it or at worse prices instead, and the data shows
//! that size.
//!
//! This test checks both statements against a small matching engine. One
//! list of maker and taker actions is matched twice: once with `X` in the
//! book (world 1, where `X`'s fills are the truth) and once without it
//! (world 0, the history a user of the simulator would have). Then:
//!
//! 1. A hypothetical order with `X`'s side, price and size, submitted to
//!    world 0 to arrive where `X` did, fills exactly what `X` filled in
//!    world 1, block by block, unless a taker stopped at its limit price
//!    with size left and did not rest (an IOC). That size is in neither
//!    book history, so there the simulator may fill less, never more, and
//!    by no more than the size those takers had left.
//! 2. Holding `X` out of world 1 gives the twin only what went past `X`:
//!    less than the truth whenever a taker stopped inside `X`.
//!
//! Everyone's actions are the same in both worlds. How others would react
//! to the order is not modeled here or anywhere else in the crate.

use hyperghost::book::Book;
use hyperghost::fidelity;
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{SimConfig, Simulator, Tif};
use hyperghost::{Class, Event, EventKind, Px, RemoveReason, Side, Sz};
use proptest::prelude::*;

/// Order id of `X`.
const X: u64 = 1_000;
/// A bid far below every limit, large enough to take any market sell.
const BACKSTOP: (u64, i64, u64) = (1, 1, 1_000_000_000);

#[derive(Clone, Debug)]
enum Op {
    /// A post-only bid.
    Add { px: i64, sz: u64 },
    /// Its owner cancels the `pick`-th bid ever added, if it still rests.
    Cancel { pick: usize },
    /// A sell that takes bids down to `limit` (no limit: a market order).
    /// What is left at the limit rests as an ask (`rests`) or is dropped.
    Sell {
        sz: u64,
        limit: Option<i64>,
        rests: bool,
    },
}

#[derive(Clone, Debug)]
struct Case {
    /// Price and size of `X`.
    x: (i64, u64),
    /// Block in which `X` is added, after that block's other adds.
    x_block: usize,
    blocks: Vec<Vec<Op>>,
}

fn op() -> impl Strategy<Value = Op> {
    let limit = prop_oneof![2 => Just(None), 3 => (95i64..=100).prop_map(Some)];
    prop_oneof![
        5 => (95i64..=100, 1u64..30).prop_map(|(px, sz)| Op::Add { px, sz }),
        2 => any::<usize>().prop_map(|pick| Op::Cancel { pick }),
        4 => (1u64..60, limit, any::<bool>()).prop_map(|(sz, limit, rests)| Op::Sell { sz, limit, rests }),
    ]
}

fn case() -> impl Strategy<Value = Case> {
    (
        (95i64..=100, 1u64..40),
        0usize..3,
        prop::collection::vec(prop::collection::vec(op(), 0..6), 3..24),
    )
        .prop_map(|(x, x_block, blocks)| Case { x, x_block, blocks })
}

/// One world: its events, and what the engine knows that the events do not
/// say.
#[derive(Default)]
struct World {
    events: Vec<Event>,
    /// `X`'s fills as (block, lots), one entry per block.
    x_fills: Vec<(u64, u64)>,
    /// Lots that traded behind `X` or through its price, or came to rest
    /// through it, while `X` rested and to the end of the block it filled
    /// in.
    past_x: u64,
    /// Lots a taker willing to sell at `X`'s price had left when it was
    /// dropped at its limit.
    dropped: u64,
    /// Lots of `X` filled by a taker that then stopped.
    stopped_in_x: u64,
}

/// Match `case`, with `X` in the book or not.
#[allow(clippy::too_many_lines)] // one engine, read top to bottom
fn world(case: &Case, with_x: bool) -> World {
    let mut w = World::default();
    // Resting bids as (oid, px, size), in time order.
    let mut bids: Vec<(u64, i64, u64)> = Vec::new();
    let mut ever: Vec<u64> = Vec::new();
    let (mut next_bid, mut next_ask) = (2_000u64, 5_000u64);
    // Bids must stay below the lowest limit of a sell that may rest.
    let mut cap = i64::MAX;
    for (b, ops) in case.blocks.iter().enumerate() {
        let ts = (b as u64 + 1) * 1_000_000;
        let mut push = |side, oid, px: i64, kind, class| {
            let seq = w.events.len() as u64;
            w.events.push(Event {
                ts_ns: ts,
                block: None,
                seq,
                oid,
                side,
                px: Px(px),
                kind,
                class,
            });
        };
        let add = |sz| EventKind::Add {
            sz: Sz(sz),
            insert_before: None,
        };
        // Makers first. Every block has one add far from the market, so
        // both worlds have the same blocks.
        if b == 0 {
            bids.push(BACKSTOP);
            push(
                Side::Bid,
                BACKSTOP.0,
                BACKSTOP.1,
                add(BACKSTOP.2),
                Class::Maker,
            );
        }
        for o in ops {
            if let Op::Add { px, sz } = *o {
                let px = px.min(cap - 1);
                bids.push((next_bid, px, sz));
                ever.push(next_bid);
                push(Side::Bid, next_bid, px, add(sz), Class::Maker);
                next_bid += 1;
            }
        }
        bids.push((next_bid, 2, 1));
        push(Side::Bid, next_bid, 2, add(1), Class::Maker);
        next_bid += 1;
        if with_x && b == case.x_block {
            bids.push((X, case.x.0, case.x.1));
            push(Side::Bid, X, case.x.0, add(case.x.1), Class::Maker);
        }
        // Then cancels.
        for o in ops {
            if let Op::Cancel { pick } = *o {
                if ever.is_empty() {
                    continue;
                }
                let oid = ever[pick % ever.len()];
                if let Some(i) = bids.iter().position(|q| q.0 == oid) {
                    let (_, px, _) = bids.remove(i);
                    let kind = EventKind::Remove {
                        reason: RemoveReason::Cancel,
                    };
                    push(Side::Bid, oid, px, kind, Class::Cancel);
                }
            }
        }
        // Then takers, each against the best bid first, oldest first.
        let (mut x_got, mut past) = (0u64, 0u64);
        // X counts what goes past it while it rests and to the end of the
        // block it fills in.
        let x_live = with_x && bids.iter().any(|q| q.0 == X);
        for o in ops {
            let Op::Sell { sz, limit, rests } = *o else {
                continue;
            };
            // A sell rests only once X is in, so X never crosses an ask.
            let rests = rests && b > case.x_block;
            let (mut left, mut from_x, mut last_was_x) = (sz, 0, false);
            while left > 0 {
                let Some(i) = (0..bids.len())
                    .filter(|&i| limit.is_none_or(|l| bids[i].1 >= l))
                    .min_by_key(|&i| (-bids[i].1, i))
                else {
                    break;
                };
                let (oid, px, have) = bids[i];
                let t = left.min(have);
                left -= t;
                last_was_x = oid == X;
                if oid == X {
                    from_x += t;
                } else if x_live {
                    // Behind X at its price, or at a worse price.
                    let x_at = bids.iter().position(|q| q.0 == X);
                    if px < case.x.0 || (px == case.x.0 && x_at.is_none_or(|k| i > k)) {
                        past += t;
                    }
                }
                let kind = if t == have {
                    bids.remove(i);
                    EventKind::Remove {
                        reason: RemoveReason::Fill,
                    }
                } else {
                    bids[i].2 = have - t;
                    EventKind::Fill {
                        before: Sz(have),
                        after: Sz(have - t),
                    }
                };
                push(Side::Bid, oid, px, kind, Class::Taker);
            }
            x_got += from_x;
            if last_was_x {
                w.stopped_in_x += from_x;
            }
            // Later bids stay below the limit of a sell that may rest,
            // whether it did or not: the two worlds must get the same
            // actions, and only one of them may have the ask.
            if let Some(l) = limit.filter(|_| rests) {
                cap = cap.min(l);
            }
            let Some(l) = limit.filter(|_| left > 0) else {
                continue;
            };
            if rests {
                push(Side::Ask, next_ask, l, add(left), Class::Taker);
                next_ask += 1;
                if x_live && l <= case.x.0 {
                    past += left;
                }
            } else if l <= case.x.0 && b >= case.x_block {
                w.dropped += left;
            }
        }
        w.past_x += past;
        if x_got > 0 {
            w.x_fills.push((b as u64, x_got));
        }
    }
    w
}

/// Fills of a hypothetical bid like `X`, submitted to `events` to arrive in
/// `X`'s block, as (block, lots), one entry per block.
fn hypothetical(case: &Case, events: &[Event]) -> Vec<(u64, u64)> {
    let replay = Replay::new(Book::default(), events, ReplayConfig::default());
    let mut sim = Simulator::unverified(replay, SimConfig::default());
    for _ in 0..case.x_block {
        sim.step().expect("a block").expect("replays");
    }
    let id = sim.submit(Side::Bid, Px(case.x.0), Sz(case.x.1), Tif::Alo);
    while let Some(b) = sim.step() {
        b.expect("replays");
    }
    assert_eq!(sim.anomalies(), 0);
    let mut out: Vec<(u64, u64)> = Vec::new();
    for f in sim.fills().iter().filter(|f| f.id == id) {
        match out.last_mut() {
            Some(l) if l.0 == f.block => l.1 += f.sz.0,
            _ => out.push((f.block, f.sz.0)),
        }
    }
    out
}

/// What the two measurements of one case came to.
#[derive(Default)]
struct Seen {
    truth: u64,
    hypothetical: u64,
    held_out: u64,
    dropped: u64,
    stopped_in_x: u64,
}

fn check(case: &Case) -> Result<Seen, TestCaseError> {
    let with = world(case, true);
    let without = world(case, false);
    let truth: u64 = with.x_fills.iter().map(|f| f.1).sum();

    // 1. The hypothetical order, in the history without X.
    let hyp = hypothetical(case, &without.events);
    let got: u64 = hyp.iter().map(|f| f.1).sum();
    prop_assert!(got <= truth, "more than the truth: {got} > {truth}");
    prop_assert!(
        truth - got <= without.dropped,
        "missed {} with only {} dropped at a limit",
        truth - got,
        without.dropped
    );
    if without.dropped == 0 {
        prop_assert_eq!(&hyp, &with.x_fills, "block by block");
    }

    // 2. X held out of the history it is in.
    let held = fidelity::holdout(&Book::default(), &with.events, &[X])
        .map_err(|e| TestCaseError::fail(format!("{e:?}")))?;
    prop_assert_eq!(held.len(), 1);
    let h = &held[0];
    prop_assert!(h.excluded.is_none());
    prop_assert_eq!(h.filled.0, truth);
    prop_assert_eq!(
        h.twin_filled.0,
        case.x.1.min(with.past_x),
        "only what went past X"
    );
    prop_assert_eq!(
        h.exact_filled.0,
        h.twin_filled.0,
        "X was the last add of its block"
    );
    Ok(Seen {
        truth,
        hypothetical: got,
        held_out: h.twin_filled.0.min(truth),
        dropped: without.dropped,
        stopped_in_x: with.stopped_in_x,
    })
}

proptest! {
    // 512 cases by default; PROPTEST_CASES raises it for a longer run.
    #![proptest_config(ProptestConfig {
        cases: std::env::var("PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(512),
        ..ProptestConfig::default()
    })]

    #[test]
    fn a_hypothetical_order_fills_what_the_real_one_would_have(case in case()) {
        check(&case)?;
    }
}

/// The plain case: A (2), X (3) and D (5) rest at one price and a market
/// sell of 4 stops inside X.
#[test]
fn a_taker_that_stops_inside_the_order() {
    let case = Case {
        x: (100, 3),
        x_block: 1,
        blocks: vec![
            vec![Op::Add { px: 100, sz: 2 }],
            vec![],
            vec![Op::Add { px: 100, sz: 5 }],
            vec![Op::Sell {
                sz: 4,
                limit: None,
                rests: false,
            }],
        ],
    };
    let with = world(&case, true);
    assert_eq!(with.x_fills, vec![(3, 2)], "A takes 2, X takes 2");
    // Without X the same sell goes on into D, and the simulator reads D's
    // fill as size that would have reached the order first.
    let without = world(&case, false);
    assert_eq!(hypothetical(&case, &without.events), vec![(3, 2)]);
    // Held out of its own history, X leaves nothing behind it to read.
    let held = fidelity::holdout(&Book::default(), &with.events, &[X]).unwrap();
    assert_eq!((held[0].filled, held[0].twin_filled), (Sz(2), Sz(0)));
}

/// The random cases reach what the test is about: takers that stop inside
/// X (where the held-out twin falls short), takers dropped at a limit
/// (where the hypothetical order may), and takers that rest through X.
#[test]
fn the_cases_reach_every_rule() {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::{Config, TestRng, TestRunner};

    let mut runner = TestRunner::new_with_rng(
        Config::default(),
        TestRng::deterministic_rng(Config::default().rng_algorithm),
    );
    let (mut total, mut short, mut exact, mut rested) = (Seen::default(), 0, 0, 0);
    for _ in 0..512 {
        let case = case().new_tree(&mut runner).unwrap().current();
        let s = check(&case).unwrap();
        short += u32::from(s.hypothetical < s.truth);
        exact += u32::from(s.dropped == 0 && s.truth > 0);
        rested += u32::from(
            world(&case, false)
                .events
                .iter()
                .any(|e| e.side == Side::Ask && e.px.0 <= case.x.0),
        );
        total.truth += s.truth;
        total.hypothetical += s.hypothetical;
        total.held_out += s.held_out;
        total.dropped += s.dropped;
        total.stopped_in_x += s.stopped_in_x;
    }
    println!(
        "truth {} lots, hypothetical {}, held out {}, stopped inside X {}; \
         {exact} cases exact with fills, {short} short of the truth, {rested} with a resting sell through X",
        total.truth, total.hypothetical, total.held_out, total.stopped_in_x
    );
    assert!(total.truth > 2_000);
    assert!(
        total.held_out < total.truth * 3 / 4,
        "the held-out twin falls well short"
    );
    assert!(
        total.hypothetical > total.truth * 9 / 10,
        "the hypothetical order does not"
    );
    assert!(total.stopped_in_x > 0 && exact > 100 && short > 3 && rested > 20);
}
