//! A phase may replace the same order twice or replace a replacement.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{Flow, SimConfig, Simulator, Status, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, Side, Sz};

#[test]
fn chained_modifies_preserve_survivors_and_fill_slots() {
    let mut events: Vec<_> = (0..4)
        .map(|seq| Event {
            ts_ns: seq + 1,
            block: None,
            seq,
            oid: seq + 1,
            side: Side::Ask,
            px: Px(110),
            kind: EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
            class: Class::Maker,
        })
        .collect();
    events[3].class = Class::Taker;
    events[3].px = Px(100);
    for flow in [Flow::Shared, Flow::PerOrder] {
        let replay = Replay::new(Book::default(), &events[..2], ReplayConfig::default());
        let mut sim = Simulator::unverified(
            replay,
            SimConfig {
                flow,
                ..Default::default()
            },
        );
        let [original, survivor, crossing, withdrawn] =
            [99, 100, 101, 102].map(|px| sim.submit(Side::Bid, Px(px), Sz(1), Tif::Alo));
        sim.step().unwrap().unwrap();
        let child = sim.modify(original, Px(100), Sz(1));
        let missed = sim.modify(original, Px(103), Sz(1));
        let rejected = sim.modify(crossing, Px(110), Sz(1));
        let replacement = sim.modify(child, Px(100), Sz(1));
        sim.step().unwrap().unwrap();
        assert!(sim.order(original).cancel_missed);
        assert_eq!(sim.order(missed).status, Status::NotModified);
        assert_eq!(sim.order(rejected).status, Status::Rejected);
        for id in [original, crossing, child] {
            assert_eq!(sim.order(id).status, Status::Canceled);
        }
        assert_eq!(
            sim.open_orders().collect::<Vec<_>>(),
            [survivor, withdrawn, replacement]
        );
        let mut sim = Simulator::resume(sim.suspend().unwrap(), &events[2..]);
        sim.cancel(withdrawn);
        sim.step().unwrap().unwrap();
        assert_eq!(
            sim.open_orders().collect::<Vec<_>>(),
            [survivor, replacement]
        );
        sim.step().unwrap().unwrap();
        assert_eq!(sim.order(survivor).status, Status::Filled);
        assert_eq!(
            sim.order(replacement).status,
            if flow == Flow::Shared {
                Status::Resting
            } else {
                Status::Filled
            }
        );
        assert_eq!(sim.order(withdrawn).status, Status::Canceled);
    }
}
