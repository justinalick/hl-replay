//! A paid maker arriving just after warm-up can jump recent resting orders.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{SimConfig, Simulator, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, Side, Sz};

#[test]
fn applied_adds_in_the_priority_window_are_still_young() {
    let add = |seq, ts_ns| Event {
        ts_ns,
        seq,
        block: Some(seq),
        oid: seq,
        side: Side::Bid,
        px: Px(100),
        class: Class::Maker,
        kind: EventKind::Add {
            sz: Sz(3),
            insert_before: None,
        },
    };
    let events = [add(1, 0), add(2, 1_000_000), add(3, 400_000_000)];
    for warm in [false, true] {
        for (rate, jumped) in [(5, 3), (6, 6)] {
            let mut replay = Replay::new(Book::default(), &events, ReplayConfig::default());
            if warm {
                for _ in 0..2 {
                    replay.step().unwrap().unwrap();
                }
            }
            let mut s = Simulator::unverified(replay, SimConfig::default())
                .with_alo_priority(rate, [(2, 5)].into_iter().collect());
            if !warm {
                for _ in 0..2 {
                    s.step().unwrap().unwrap();
                }
            }
            let id = s.submit(Side::Bid, Px(100), Sz(1), Tif::Alo);
            s.step().unwrap().unwrap();
            assert_eq!(s.priority_effect(id), Some((Sz(jumped), Sz(0))));
            assert_eq!(s.queue_position(id).unwrap().ahead, Sz(9 - jumped));
        }
    }
}
