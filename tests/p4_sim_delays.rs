//! Pending actions keep their original latency through empty replay windows.
use hyperghost::delays::Delays;
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{SimConfig, Simulator, Status, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, Side, Sz};
use std::num::NonZeroU64;

#[test]
fn changing_delays_preserves_actions_waiting_for_the_first_timestamp() {
    let events = [0, 1, 2].map(|seq| Event {
        ts_ns: seq + 1,
        seq,
        block: None,
        oid: seq + 1,
        side: Side::Ask,
        px: Px(101),
        class: Class::Maker,
        kind: EventKind::Add {
            sz: Sz(5),
            insert_before: None,
        },
    });
    let one = NonZeroU64::MIN;
    let three = NonZeroU64::new(3).unwrap();
    let run = |empty_start: bool, change: bool| {
        let replay = Replay::new(
            Book::default(),
            if empty_start { &[] } else { &events[..] },
            ReplayConfig::default(),
        );
        let mut sim = Simulator::unverified(replay, SimConfig::default())
            .with_delays(Delays::fixed(three, one, three), 7);
        let old = sim.submit(Side::Bid, Px(99), Sz(1), Tif::Alo);
        let ioc = sim.submit(Side::Bid, Px(101), Sz(1), Tif::Ioc);
        sim.cancel(old);
        if change {
            sim = sim.with_delays(Delays::fixed(one, three, one), 8);
        }
        let new = sim.submit(Side::Bid, Px(100), Sz(1), Tif::Alo);
        if empty_start {
            sim = Simulator::resume(sim.suspend().unwrap(), &events);
        }
        sim.step().unwrap().unwrap();
        let first = [old, ioc, new].map(|id| sim.order(id).status);
        while let Some(block) = sim.step() {
            block.unwrap();
        }
        (first, sim.orders().to_vec(), sim.fills().to_vec())
    };
    for change in [false, true] {
        let expected = run(false, change);
        assert_eq!(
            expected.0,
            [
                Status::Resting,
                Status::Pending,
                if change {
                    Status::Pending
                } else {
                    Status::Resting
                }
            ]
        );
        assert_eq!(expected.1[0].status, Status::Canceled);
        assert_eq!(expected.2[0].block, 2);
        assert_eq!(run(true, change), expected);
    }
}
