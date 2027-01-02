//! Updating historical priority data across a cut must preserve queue order.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{PRIORITY_FEES_LIVE_NS, SimConfig, Simulator, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz};

fn filled(
    cut: bool,
    first_rate: Option<u64>,
    rate: u64,
    elapsed_ms: u64,
    impact: bool,
) -> (Sz, Sz) {
    let tick = Event {
        seq: 1,
        ts_ns: PRIORITY_FEES_LIVE_NS,
        oid: 1,
        px: Px(101),
        side: Side::Ask,
        block: None,
        class: Class::Maker,
        kind: EventKind::Add {
            sz: Sz(3),
            insert_before: None,
        },
    };
    let payer = Event {
        seq: 2,
        ts_ns: tick.ts_ns + elapsed_ms * 1_000_000,
        oid: 2,
        side: Side::Bid,
        px: Px(100),
        ..tick
    };
    let trade = Event {
        seq: 3,
        class: Class::Taker,
        kind: EventKind::Remove {
            reason: RemoveReason::Fill,
        },
        ..payer
    };
    let events = [tick, payer, trade];
    let first = if cut { &events[..1] } else { &events[..] };
    let replay = Replay::new(Book::default(), first, ReplayConfig::default());
    let rates = || [(payer.oid, rate)].into_iter().collect();
    let cfg = SimConfig {
        impact,
        ..SimConfig::default()
    };
    let mut sim = Simulator::unverified(replay, cfg);
    if let Some(own) = first_rate {
        sim = sim.with_alo_priority(
            own,
            if cut {
                rustc_hash::FxHashMap::default()
            } else {
                rates()
            },
        );
    }
    let cheap = sim.submit(Side::Bid, Px(100), Sz(2), Tif::Alo);
    sim.step().unwrap().unwrap();
    if cut {
        let carry = sim.suspend().unwrap();
        sim = Simulator::resume(carry, &events[1..]).with_alo_priority(10, rates());
    } else {
        sim.set_alo_rate(10);
    }
    let dear = sim.submit(Side::Bid, Px(100), Sz(1), Tif::Alo);
    sim.step().unwrap().unwrap();
    assert_eq!(
        sim.alo_priority_fees(),
        1_000 + 200 * u128::from(first_rate.unwrap_or(0))
    );
    (sim.order(cheap).filled, sim.order(dear).filled)
}

#[test]
fn new_window_payer_passes_only_the_cheaper_resting_order() {
    for impact in [false, true] {
        for cut in [false, true] {
            assert_eq!(filled(cut, Some(5), 7, 399, impact), (Sz(0), Sz(1)));
        }
    }
}

#[test]
fn equal_rate_and_closed_window_keep_time_priority() {
    for impact in [false, true] {
        for cut in [false, true] {
            assert_eq!(filled(cut, Some(5), 5, 399, impact), (Sz(2), Sz(1)));
            assert_eq!(filled(cut, Some(5), 7, 400, impact), (Sz(2), Sz(1)));
        }
    }
}

#[test]
fn enabling_rates_after_placement_keeps_the_resting_order_unpaid() {
    for impact in [false, true] {
        assert_eq!(filled(true, None, 7, 399, impact), (Sz(0), Sz(1)));
    }
}
