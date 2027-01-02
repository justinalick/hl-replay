//! Changing the default fee must not reprice orders in flight.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{SimConfig, Simulator, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, Side, Sz};
use rustc_hash::FxHashMap;

#[test]
fn updating_priority_keeps_the_pending_orders_rate_and_rank() {
    let events = [Event {
        ts_ns: 1,
        seq: 0,
        block: None,
        oid: 1,
        side: Side::Ask,
        px: Px(100),
        class: Class::Taker,
        kind: EventKind::Add {
            sz: Sz(1),
            insert_before: None,
        },
    }];
    for (old_rate, new_rate) in [(3, 5), (5, 3), (3, 3), (0, 5)] {
        for reset_default in [false, true] {
            let replay = Replay::new(Book::default(), &events, ReplayConfig::default());
            let mut sim = Simulator::unverified(replay, SimConfig::default())
                .with_alo_priority(old_rate, FxHashMap::default());
            let old = sim.submit(Side::Bid, Px(100), Sz(1), Tif::Alo);
            if reset_default {
                sim = sim.with_alo_priority(new_rate, FxHashMap::default());
            } else {
                sim.set_alo_rate(new_rate);
            }
            let new = sim.submit(Side::Bid, Px(100), Sz(1), Tif::Alo);
            sim.step().unwrap().unwrap();
            assert_eq!(
                sim.alo_priority_fees(),
                100 * u128::from(old_rate + new_rate)
            );
            assert_eq!(
                sim.fills()[0].id,
                if old_rate >= new_rate { old } else { new }
            );
        }
    }
}
