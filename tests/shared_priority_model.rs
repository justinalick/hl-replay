//! Hypothetical and historical post-only bids arrive at one price, each
//! paying a random priority rate, and a model that keeps the level as one
//! list says where each hypothetical order stands: Hyperliquid sorts an
//! arrival into the tail of orders younger than 400 ms, highest rate first,
//! equal rates in time order. The simulator keeps no such list (each order
//! has its own count of what is ahead, and the hypothetical orders an order
//! among themselves), so this checks that the two agree, inside one window
//! and across several.

// The made-up sizes, prices and counts are small.
#![allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]

use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{Flow, OrderId, PRIORITY_FEES_LIVE_NS, SimConfig, Simulator, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz};
use rustc_hash::FxHashMap;

const T: u64 = PRIORITY_FEES_LIVE_NS;
const MS: u64 = 1_000_000;

struct Rng(u64);

impl Rng {
    fn next(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    /// Index of the hypothetical order, or `None` for a real one.
    own: Option<usize>,
    oid: u64,
    rate: u64,
    sz: u64,
    /// Block time of its arrival.
    ts: u64,
}

/// Where an order paying `rate` goes in a tail sorted by rate.
fn place(tail: &[Entry], rate: u64, now: u64) -> usize {
    let mut i = tail.len();
    // Only orders younger than the window are in the sorted tail.
    while i > 0 && now < tail[i - 1].ts + 400 * MS && tail[i - 1].rate < rate {
        i -= 1;
    }
    i
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Real { oid: u64, rate: u64, sz: u64 },
    Own { rate: u64, sz: u64, gtc: bool },
}

/// (plan, what the model and the simulator say each hypothetical order has
/// ahead, what each fills).
#[allow(clippy::type_complexity)]
fn case(seed: u64, flow: Flow) -> (Vec<Step>, Vec<(u64, u64)>, Vec<(u64, u64)>) {
    let c = case_spaced(seed, flow, 10, 4 + 14);
    (c.0, c.1, c.2)
}

/// [`case`] with `step_ms` between arrivals and under `max` of them.
#[allow(clippy::type_complexity, clippy::too_many_lines)] // one market, built step by step
fn case_spaced(
    seed: u64,
    flow: Flow,
    step_ms: u64,
    max: u64,
) -> (Vec<Step>, Vec<(u64, u64)>, Vec<(u64, u64)>, bool) {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let n = 2 + rng.next(max - 2);
    let rates = [0, 0, 3, 5, 7];
    let mut plan = Vec::new();
    for k in 0..n {
        if rng.next(5) < 2 {
            plan.push(Step::Own {
                rate: rates[rng.next(5) as usize],
                sz: 1 + rng.next(4),
                gtc: rng.next(6) == 0,
            });
        } else {
            plan.push(Step::Real {
                oid: 100 + k,
                rate: rates[rng.next(5) as usize],
                sz: 1 + rng.next(5),
            });
        }
    }

    // The events: block 0 seeds an old bid of 9 lots; then one arrival per
    // block, 10 ms apart, so everything is inside one window.
    let mut ev: Vec<Event> = Vec::new();
    let mut push = |ts: u64, oid: u64, side: Side, px: i64, kind: EventKind, class: Class| {
        let seq = ev.len() as u64;
        ev.push(Event {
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
    let add = |sz: u64, before: Option<u64>| EventKind::Add {
        sz: Sz(sz),
        insert_before: before,
    };
    push(T, 1, Side::Bid, 100, add(9, None), Class::Maker);
    push(T, 2, Side::Ask, 200, add(1, None), Class::Maker);
    let t1 = T + 1_000 * MS;
    let mut history: Vec<Entry> = Vec::new(); // the real orders alone
    let mut world: Vec<Entry> = Vec::new(); // with ours among them
    let mut rate_of: FxHashMap<u64, u64> = FxHashMap::default();
    let mut owns = 0;
    for (k, s) in plan.iter().enumerate() {
        let ts = t1 + step_ms * MS * k as u64;
        match *s {
            Step::Real { oid, rate, sz } => {
                let e = Entry {
                    own: None,
                    oid,
                    rate,
                    sz,
                    ts,
                };
                let i = place(&history, rate, ts);
                let before = history.get(i).map(|h| h.oid);
                history.insert(i, e);
                let j = place(&world, rate, ts);
                world.insert(j, e);
                if rate > 0 {
                    rate_of.insert(oid, rate);
                }
                push(ts, oid, Side::Bid, 100, add(sz, before), Class::Maker);
            }
            Step::Own { rate, sz, gtc } => {
                let rate = if gtc { 0 } else { rate };
                let e = Entry {
                    own: Some(owns),
                    oid: 0,
                    rate,
                    sz,
                    ts,
                };
                owns += 1;
                let j = place(&world, rate, ts);
                world.insert(j, e);
                // Something for the block to hold.
                push(
                    ts,
                    1_000 + k as u64,
                    Side::Ask,
                    300 + k as i64,
                    add(1, None),
                    Class::Maker,
                );
            }
        }
    }
    // Sell flow eats the old order and then a random number of the real
    // orders from the front, the last one in part.
    let ts = t1 + step_ms * MS * plan.len() as u64;
    let eat = rng.next(history.len() as u64 + 1) as usize;
    let mut trades: Vec<(u64, u64)> = Vec::new(); // (oid, lots)
    push(
        ts,
        1,
        Side::Bid,
        100,
        EventKind::Remove {
            reason: RemoveReason::Fill,
        },
        Class::Taker,
    );
    for (i, h) in history.iter().take(eat).enumerate() {
        if i + 1 == eat && h.sz > 1 && rng.next(2) == 0 {
            let d = 1 + rng.next(h.sz - 1);
            let kind = EventKind::Fill {
                before: Sz(h.sz),
                after: Sz(h.sz - d),
            };
            push(ts, h.oid, Side::Bid, 100, kind, Class::Taker);
            trades.push((h.oid, d));
        } else {
            let kind = EventKind::Remove {
                reason: RemoveReason::Fill,
            };
            push(ts, h.oid, Side::Bid, 100, kind, Class::Taker);
            trades.push((h.oid, h.sz));
        }
    }

    // The model: size ahead once everything has arrived, then the fills.
    let mut ahead_model = vec![0; owns];
    let mut queued = 9;
    for w in &world {
        match w.own {
            Some(i) => ahead_model[i] = queued,
            None => queued += w.sz,
        }
    }
    let mut left: Vec<u64> = vec![0; owns];
    for w in &world {
        if let Some(i) = w.own {
            left[i] = w.sz;
        }
    }
    let mut filled_model = vec![0; owns];
    for &(oid, lots) in &trades {
        let at = world
            .iter()
            .position(|w| w.own.is_none() && w.oid == oid)
            .unwrap();
        let mut pool = lots;
        for w in &world[..at] {
            if let Some(i) = w.own {
                let f = pool.min(left[i]);
                left[i] -= f;
                filled_model[i] += f;
                pool -= f;
            }
        }
    }

    // The simulator.
    let r = Replay::new(Book::default(), &ev, ReplayConfig::default());
    let cfg = SimConfig {
        flow,
        ..SimConfig::default()
    };
    let mut s = Simulator::unverified(r, cfg).with_alo_priority(0, rate_of);
    s.step().unwrap().unwrap();
    let mut ids: Vec<OrderId> = Vec::new();
    for st in &plan {
        if let Step::Own { rate, sz, gtc } = *st {
            s.set_alo_rate(rate);
            let tif = if gtc { Tif::Gtc } else { Tif::Alo };
            ids.push(s.submit(Side::Bid, Px(100), Sz(sz), tif));
        }
        s.step().unwrap().unwrap();
    }
    let ahead_sim: Vec<u64> = ids
        .iter()
        .map(|&id| s.queue_position(id).unwrap().ahead.0)
        .collect();
    while let Some(b) = s.step() {
        b.unwrap();
    }
    let filled_sim: Vec<u64> = ids.iter().map(|&id| s.order(id).filled.0).collect();
    (
        plan,
        ahead_model.into_iter().zip(ahead_sim).collect(),
        filled_model.into_iter().zip(filled_sim).collect(),
        // Whether the real orders stand in the model as history has them.
        world
            .iter()
            .filter(|w| w.own.is_none())
            .map(|w| w.oid)
            .eq(history.iter().map(|h| h.oid)),
    )
}

#[test]
fn inside_one_window_the_level_is_sorted_by_rate() {
    for seed in 1..=4_000 {
        let (plan, ahead, filled) = case(seed, Flow::Shared);
        assert!(
            ahead.iter().all(|a| a.0 == a.1) && filled.iter().all(|f| f.0 == f.1),
            "seed {seed}: {plan:?}\n  ahead (model, simulator) {ahead:?}\n  filled {filled:?}"
        );
    }
}

/// The cases have teeth: hypothetical orders jump and are jumped, most fill
/// something, and each order on its own fills differently.
#[test]
fn the_cases_are_not_trivial() {
    let (mut owns, mut filled_lots, mut differ, mut reordered) = (0, 0, 0, 0);
    for seed in 1..=4_000 {
        let (_, ahead, filled) = case(seed, Flow::Shared);
        owns += ahead.len();
        filled_lots += filled.iter().map(|f| f.1).sum::<u64>();
        // A later hypothetical order with less ahead than an earlier one.
        reordered += u64::from(ahead.windows(2).any(|w| w[1].1 < w[0].1));
        let alone = case(seed, Flow::PerOrder).2;
        differ += u64::from(alone.iter().zip(&filled).any(|(a, b)| a.1 != b.1));
    }
    assert!(owns > 4_000 && filled_lots > 4_000 && reordered > 200 && differ > 200);
}

/// Arrivals 150 ms apart, so orders leave the window while others are
/// still in it. Only the size ahead is compared. Cases where a historical
/// order would stand elsewhere with our orders in the list than the data
/// has it are left out: the recorded trades cannot show those.
#[test]
fn across_windows_the_place_follows_the_tail_rule() {
    let mut compared = 0;
    for seed in 1..=20_000 {
        let (plan, ahead, _, as_recorded) = case_spaced(seed, Flow::Shared, 150, 7);
        if as_recorded {
            compared += 1;
            assert!(
                ahead.iter().all(|a| a.0 == a.1),
                "seed {seed}: {plan:?}\n  ahead (model, simulator) {ahead:?}"
            );
        }
    }
    assert!(compared > 10_000);
}
