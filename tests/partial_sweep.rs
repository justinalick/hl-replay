//! Match-time removals can be published after a sweep through the next price.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{SimConfig, Simulator, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz};

#[test]
fn deferred_partial_fill_leaves_the_remainder_of_a_sweep_for_the_next_order() {
    let event = |ts_ns, seq, oid, px, kind| Event {
        ts_ns,
        block: None,
        seq,
        oid,
        side: Side::Bid,
        px: Px(px),
        kind,
        class: Class::Taker,
    };
    let add = |sz| EventKind::Add {
        sz: Sz(sz),
        insert_before: None,
    };
    let events = [
        event(1, 1, 10, 99, add(4)),
        event(2, 2, 11, 100, add(2)),
        event(
            3,
            3,
            11,
            100,
            EventKind::Remove {
                reason: RemoveReason::Fill,
            },
        ),
        event(
            3,
            4,
            10,
            99,
            EventKind::Fill {
                before: Sz(4),
                after: Sz(2),
            },
        ),
        event(
            3,
            5,
            1,
            100,
            EventKind::Remove {
                reason: RemoveReason::SystemCancel(12),
            },
        ),
    ];
    let mut book = Book::default();
    book.add(1, Side::Bid, Px(100), Sz(1), None).unwrap();
    let replay = Replay::new(book, &events, ReplayConfig::default());
    let mut s = Simulator::unverified(replay, SimConfig::default());
    let x = s.submit(Side::Bid, Px(100), Sz(3), Tif::Alo);
    let y = s.submit(Side::Bid, Px(100), Sz(3), Tif::Alo);
    while let Some(b) = s.step() {
        b.unwrap();
    }
    assert_eq!(s.order(x).filled, Sz(3));
    assert_eq!(s.order(y).filled, Sz(1));
    assert_eq!(s.queue_position(y).unwrap().remaining, Sz(2));
    assert_eq!(s.anomalies(), 0);
}
