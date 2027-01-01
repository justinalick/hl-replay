//! Taker depletion must still track history when no makers are resting.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{SimConfig, Simulator, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz};

#[test]
fn idle_impact_replay_tracks_fills_and_reused_order_ids() {
    let add = |seq, oid| Event {
        ts_ns: seq + 1,
        block: None,
        seq,
        oid,
        side: Side::Ask,
        px: Px(if oid == 1 { 100 } else { 110 }),
        kind: EventKind::Add {
            sz: Sz(10),
            insert_before: None,
        },
        class: Class::Maker,
    };
    let events = [
        add(0, 1),
        add(1, 2),
        Event {
            kind: EventKind::Fill {
                before: Sz(10),
                after: Sz(3),
            },
            class: Class::Taker,
            ..add(2, 1)
        },
        add(3, 3),
        Event {
            kind: EventKind::Remove {
                reason: RemoveReason::Cancel,
            },
            class: Class::Cancel,
            ..add(4, 1)
        },
        add(5, 1),
    ];
    for impact in [true, false] {
        let replay = Replay::new(Book::default(), &events[..3], ReplayConfig::default());
        let mut sim = Simulator::unverified(
            replay,
            SimConfig {
                impact,
                ..Default::default()
            },
        );
        sim.step().unwrap().unwrap();
        let first = sim.submit(Side::Bid, Px(100), Sz(6), Tif::Ioc);
        sim.step().unwrap().unwrap();
        assert_eq!(sim.order(first).filled, Sz(6));
        sim.step().unwrap().unwrap();
        let mut sim = Simulator::resume(sim.suspend().unwrap(), &events[3..]);
        let next = sim.submit(Side::Bid, Px(100), Sz(10), Tif::Ioc);
        sim.step().unwrap().unwrap();
        assert_eq!(sim.order(next).filled, Sz(if impact { 0 } else { 3 }));
        sim.step().unwrap().unwrap();
        let reused = sim.submit(Side::Bid, Px(100), Sz(10), Tif::Ioc);
        sim.step().unwrap().unwrap();
        assert_eq!(sim.order(reused).filled, Sz(10));
    }
}
