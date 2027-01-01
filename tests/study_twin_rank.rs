//! Joint allocation must preserve the canceled quotes' original queue order.
use hyperghost::study::{UnfilledIoc, cancels_before_takers_with_iocs};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Scale, Side, Sz};

fn check(ioc: bool) {
    for side in [Side::Bid, Side::Ask] {
        let opposite = if side == Side::Bid {
            Side::Ask
        } else {
            Side::Bid
        };
        for jumped in [true, false] {
            for cancels in [[1, 2], [2, 1]] {
                let mut book = Book::default();
                let px = Px(100);
                book.add(1, side, px, Sz(1), None).unwrap();
                book.add(2, side, px, Sz(5), jumped.then_some(1)).unwrap();
                let mut events = vec![];
                for (seq, oid) in (1..).zip(cancels) {
                    events.push(Event {
                        ts_ns: 1,
                        block: None,
                        seq,
                        oid,
                        side,
                        px,
                        kind: EventKind::Remove {
                            reason: RemoveReason::Cancel,
                        },
                        class: Class::Cancel,
                    });
                }
                let taker = UnfilledIoc {
                    ts_ns: 1,
                    side: opposite,
                    px,
                    sz: Sz(2),
                };
                let iocs = if ioc {
                    vec![taker]
                } else {
                    events.push(Event {
                        ts_ns: 1,
                        block: None,
                        seq: 3,
                        oid: 3,
                        side: opposite,
                        px,
                        kind: EventKind::Add {
                            sz: taker.sz,
                            insert_before: None,
                        },
                        class: Class::Taker,
                    });
                    vec![]
                };
                let r = cancels_before_takers_with_iocs(book, &events, Scale::perp(2), &[], &iocs)
                    .unwrap();
                // Two lots stop in the five-lot order only if it jumped order 1.
                let expected = if jumped { 1 } else { 2 };
                assert_eq!(r.joint_ioc.orders, expected);
                assert_eq!(r.joint_ioc.fills, expected);
                if !ioc {
                    assert_eq!(r.after_all_joint.orders, expected);
                }
            }
        }
    }
}
#[test]
fn retain_queue_order_for_residuals() {
    check(false);
}
#[test]
fn retain_queue_order_for_iocs() {
    check(true);
}
