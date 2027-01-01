//! Paid placements share history only while their view of the book is identical.
use hyperghost::{
    Book, Class, Event, EventKind, Px, Side, Sz,
    replay::{Replay, ReplayConfig},
    sim::{SimConfig, Simulator, Tif},
};

#[test]
fn paid_placements_observe_new_adds_expiration_and_impact() {
    let add = |oid, ts_ns| Event {
        oid,
        seq: oid,
        block: Some(oid),
        ts_ns,
        side: Side::Bid,
        px: Px(30),
        class: Class::Maker,
        kind: EventKind::Add {
            sz: Sz(5),
            insert_before: None,
        },
    };
    let events = [add(1, 0), add(2, 1), add(3, 400_000_000)];
    for impact in [true, false] {
        let cfg = SimConfig {
            impact,
            ..SimConfig::default()
        };
        let mut sim = Simulator::unverified(
            Replay::new(Book::default(), &events, ReplayConfig::default()),
            cfg,
        )
        .with_alo_priority(1, rustc_hash::FxHashMap::default());
        for lots in [5, if impact { 8 } else { 10 }, 5] {
            let a = sim.submit(Side::Bid, Px(30), Sz(1), Tif::Alo);
            let b = sim.submit(Side::Bid, Px(30), Sz(1), Tif::Alo);
            sim.submit(Side::Ask, Px(30), Sz(2), Tif::Ioc);
            sim.step().unwrap().unwrap();
            for id in [a, b] {
                assert_eq!(sim.priority_effect(id), Some((Sz(lots), Sz(0))));
            }
        }
    }
}
