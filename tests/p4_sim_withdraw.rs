//! Bulk withdrawals retire all queues without affecting later arrivals.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{Flow, SimConfig, Simulator, Status, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, Side, Sz};

fn events() -> [Event; 2] {
    [0, 1].map(|seq| Event {
        ts_ns: seq + 1,
        seq,
        block: None,
        oid: seq + 1,
        side: Side::Ask,
        px: if seq == 0 { Px(101) } else { Px(99) },
        class: if seq == 0 { Class::Maker } else { Class::Taker },
        kind: EventKind::Add {
            sz: Sz(5),
            insert_before: None,
        },
    })
}

#[test]
fn withdrawal_clears_price_index_and_preserves_priority_history() {
    let events = events();
    for flow in [Flow::Shared, Flow::PerOrder] {
        let replay = Replay::new(Book::default(), &events, ReplayConfig::default());
        let mut sim = Simulator::unverified(
            replay,
            SimConfig {
                flow,
                ..SimConfig::default()
            },
        )
        .with_alo_priority(0, rustc_hash::FxHashMap::default());
        let old: Vec<_> = (0..256)
            .map(|i| sim.submit(Side::Bid, Px(99 + i % 2), Sz(1), Tif::Alo))
            .collect();
        sim.set_alo_rate(5);
        let paid = sim.submit(Side::Bid, Px(100), Sz(1), Tif::Alo);
        sim.step().unwrap().unwrap();
        let replacement = sim.modify(paid, Px(100), Sz(1));
        sim.cancel(old[0]);
        sim.withdraw_all();
        assert_eq!(sim.open_orders().count(), 0);
        assert!(sim.orders().iter().all(|o| o.status == Status::Canceled));
        assert_eq!(sim.priority_effect(paid), Some((Sz(0), Sz(0))));
        assert_eq!(sim.priority_effect(replacement), None);
        assert_eq!(sim.alo_priority_fees(), 500);
        let next = sim.submit(Side::Bid, Px(100), Sz(1), Tif::Alo);
        sim.step().unwrap().unwrap();
        assert_eq!(sim.fills().len(), 1);
        assert_eq!(sim.fills()[0].id, next);
        assert_eq!(sim.open_orders().count(), 0);
    }
}
