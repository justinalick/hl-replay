//! Resting at an existing price must account for exactly the live orders.
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz, sim::Queue};

#[test]
fn queue_after_cancels_and_priority_insertions() {
    for side in [Side::Bid, Side::Ask] {
        let mut book = Book::default();
        let px = Px(500);
        let template = Event {
            seq: 0,
            oid: 0,
            ts_ns: 1,
            px,
            side,
            class: Class::Maker,
            block: None,
            kind: EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
        };
        assert_eq!(Queue::join_back(&book, side, px, Sz(7)).ahead(), Sz(0));
        let mut total = 0;
        for oid in 1..=96 {
            book.apply(&Event {
                seq: oid,
                oid,
                kind: EventKind::Add {
                    sz: Sz(oid),
                    insert_before: (oid > 1).then_some(1),
                },
                ..template
            })
            .unwrap();
            total += oid;
            assert_eq!(Queue::join_back(&book, side, px, Sz(7)).ahead(), Sz(total));
        }
        for oid in 1..=96 {
            assert_eq!(
                Queue::join_back_hiding(&book, side, px, Sz(7), oid).ahead(),
                Sz(total - oid)
            );
            book.apply(&Event {
                seq: 96 + oid,
                oid,
                class: Class::Cancel,
                kind: EventKind::Remove {
                    reason: RemoveReason::Cancel,
                },
                ..template
            })
            .unwrap();
            total -= oid;
            assert_eq!(Queue::join_back(&book, side, px, Sz(7)).ahead(), Sz(total));
        }
    }
}
