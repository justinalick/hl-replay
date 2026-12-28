//! The invisible queue cannot make a resting hypothetical order fill
//! (`docs/fidelity-plan.md`, section 5).
//!
//! An Oxford window seeds only the orders that some event in it touches.
//! An order resting from before the window that nothing touches is not in
//! the book. Under price-time priority, history can show a trade behind or
//! through such an order only if it traded first, which would touch it. So
//! the simulator, which fills a resting order only on trades behind or
//! through it, or on an order that rests through its price, should fill the
//! same with or without it. Only the queue it reports ahead changes.
//!
//! The test builds random histories, picks a bid `G` that history leaves
//! consistent with an untouched order (no trade on a bid below its price,
//! none at its price on an order added after it), and runs the same
//! hypothetical orders with and without `G` in the starting book. Bids that
//! do not cross the asks, and asks above `G`, must get the same fills and
//! the same statuses; bids at `G`'s price must report `G` ahead of them
//! until the visible queue ahead is gone. Orders that reach `G`'s price
//! from the other side are left out: there `G` would change what a
//! hypothetical taker finds and when post-only is rejected, which the
//! fidelity report states as the invisible queue's other effects.

// Every value cast here is below 1,000.
#![allow(clippy::cast_possible_wrap, clippy::cast_possible_truncation)]

use std::num::NonZeroU64;

use hyperghost::book::Book;
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{SimConfig, Simulator, Tif};
use hyperghost::{Class, Event, EventKind, Px, RemoveReason, Side, Sz};
use proptest::prelude::*;

const G: u64 = 1_000_000;

#[derive(Clone, Debug)]
struct Hist {
    events: Vec<Event>,
    start: Vec<(u64, Side, i64, u64)>,
    /// Orders added inside the history (behind anything seeded).
    added: Vec<u64>,
}

fn build(ops: &[(u8, u64, u64)], seeds: &[(bool, u64, u64)]) -> Hist {
    let mut live: Vec<(u64, Side, i64, u64)> = Vec::new();
    let mut start = Vec::new();
    for (i, &(bid, px, sz)) in seeds.iter().enumerate() {
        let side = if bid { Side::Bid } else { Side::Ask };
        let px = if bid {
            90 + px as i64 % 11
        } else {
            101 + px as i64 % 10
        };
        let o = (i as u64 + 1, side, px, 1 + sz % 9);
        start.push(o);
        live.push(o);
    }
    let mut events = Vec::new();
    let mut added = Vec::new();
    let mut next_oid = 1000;
    let mut ts = 1u64;
    let push = |events: &mut Vec<Event>, ts, oid, side, px, kind, class| {
        let seq = events.len() as u64;
        events.push(Event {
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
    for &(op, a, b) in ops {
        ts += u64::from(op % 3 != 0); // about a third share the block before
        match op % 4 {
            0 | 1 => {
                let bid = a % 2 == 0;
                let side = if bid { Side::Bid } else { Side::Ask };
                let px = if bid {
                    90 + (a / 2) as i64 % 11
                } else {
                    101 + (a / 2) as i64 % 10
                };
                let sz = 1 + b % 9;
                let class = if op % 4 == 0 {
                    Class::Maker
                } else {
                    Class::Taker
                };
                let k = EventKind::Add {
                    sz: Sz(sz),
                    insert_before: None,
                };
                push(&mut events, ts, next_oid, side, px, k, class);
                live.push((next_oid, side, px, sz));
                added.push(next_oid);
                next_oid += 1;
            }
            2 if !live.is_empty() => {
                let i = (a as usize) % live.len();
                let (oid, side, px, sz) = live[i];
                let cut = 1 + b % sz;
                let k = EventKind::Fill {
                    before: Sz(sz),
                    after: Sz(sz - cut),
                };
                push(&mut events, ts, oid, side, px, k, Class::Taker);
                if cut == sz {
                    let k = EventKind::Remove {
                        reason: RemoveReason::Fill,
                    };
                    push(&mut events, ts, oid, side, px, k, Class::Taker);
                    live.remove(i);
                } else {
                    live[i].3 = sz - cut;
                }
            }
            3 if !live.is_empty() => {
                let i = (a as usize) % live.len();
                let (oid, side, px, _) = live.remove(i);
                let k = EventKind::Remove {
                    reason: RemoveReason::Cancel,
                };
                push(&mut events, ts, oid, side, px, k, Class::Cancel);
            }
            _ => {}
        }
    }
    Hist {
        events,
        start,
        added,
    }
}

/// Bid prices where an untouched order `G`, at the back of its level in
/// the starting book, is consistent with history.
fn consistent_prices(h: &Hist) -> Vec<i64> {
    (90..=100)
        .filter(|&pg| {
            h.events.iter().all(|e| {
                let trades = matches!(
                    e.kind,
                    EventKind::Fill { .. }
                        | EventKind::Remove {
                            reason: RemoveReason::Fill
                        }
                );
                !(trades
                    && e.side == Side::Bid
                    && (e.px.0 < pg || (e.px.0 == pg && h.added.contains(&e.oid))))
            })
        })
        .collect()
}

fn book(h: &Hist, g: Option<(i64, u64)>) -> Book {
    let mut b = Book::default();
    for &(oid, side, px, sz) in &h.start {
        b.add(oid, side, Px(px), Sz(sz), None).unwrap();
    }
    if let Some((px, sz)) = g {
        b.add(G, Side::Bid, Px(px), Sz(sz), None).unwrap();
    }
    b
}

type Orders = Vec<(u64, bool, u64, u64, bool)>;

fn run(h: &Hist, g: Option<(i64, u64)>, pg: i64, orders: &Orders) -> Vec<String> {
    let start = book(h, g);
    let mut sim = Simulator::unverified(
        Replay::new(start, &h.events, ReplayConfig::default()),
        SimConfig {
            latency: NonZeroU64::new(1).unwrap(),
            ..SimConfig::default()
        },
    );
    let mut ids = Vec::new();
    let mut out = Vec::new();
    loop {
        let done = sim.replay().blocks_done();
        for &(at, bid, px, sz, alo) in orders {
            if at % 50 == done {
                // Bids at or below 100 (never crossing the asks), asks
                // above G's price.
                let (side, px) = if bid {
                    (Side::Bid, Px(90 + (px % 11) as i64))
                } else {
                    (Side::Ask, Px((pg + 1).max(101) + (px % 10) as i64))
                };
                let tif = if alo { Tif::Alo } else { Tif::Gtc };
                ids.push(sim.submit(side, px, Sz(1 + sz % 9), tif));
            }
        }
        match sim.step() {
            None => break,
            Some(r) => {
                r.unwrap();
            }
        }
    }
    for &id in &ids {
        out.push(format!("{:?}", sim.order(id)));
    }
    for f in sim.fills() {
        out.push(format!("{f:?}"));
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]
    #[test]
    fn an_untouched_order_never_changes_a_resting_fill(
        seeds in prop::collection::vec((any::<bool>(), 0u64..100, 0u64..100), 0..12),
        ops in prop::collection::vec((0u8..12, 0u64..1000, 0u64..100), 1..80),
        orders in prop::collection::vec((0u64..50, any::<bool>(), 0u64..100, 0u64..100, any::<bool>()), 1..8),
        pick in 0usize..11,
        gsz in 1u64..10,
    ) {
        let h = build(&ops, &seeds);
        let ok = consistent_prices(&h);
        prop_assume!(!ok.is_empty());
        let pg = ok[pick % ok.len()];
        let with = run(&h, Some((pg, gsz)), pg, &orders);
        let without = run(&h, None, pg, &orders);
        prop_assert_eq!(with, without);
    }
}

/// The queue ahead is where the invisible order shows: a bid at `G`'s price
/// reports `G`'s size ahead of it with `G`, and none without.
#[test]
fn an_untouched_order_shows_up_only_in_the_queue_ahead() {
    let h = build(&[(0, 0, 3)], &[]); // one bid of 4 at 90, added at ts 1
    let at_90 = |g| {
        let mut sim = Simulator::unverified(
            Replay::new(book(&h, g), &h.events, ReplayConfig::default()),
            SimConfig::default(),
        );
        let id = sim.submit(Side::Bid, Px(90), Sz(1), Tif::Alo);
        sim.step().unwrap().unwrap();
        sim.queue_position(id).unwrap().ahead
    };
    assert_eq!(at_90(Some((90, 5))), Sz(9));
    assert_eq!(at_90(None), Sz(4));
}
