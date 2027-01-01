//! A batch can have several unfilled IOCs with different limits and sides.
use hyperghost::study::{UnfilledIoc, cancels_before_takers_with_iocs};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Scale, Side, Sz};

#[test]
fn repeated_iocs_consume_the_remaining_twins_of_each_side() {
    let mut book = Book::default();
    let mut events = vec![];
    for (oid, side, px) in [
        (1, Side::Bid, 98),
        (2, Side::Bid, 99),
        (3, Side::Ask, 102),
        (4, Side::Ask, 101),
    ] {
        book.add(oid, side, Px(px), Sz(3), None).unwrap();
        events.push(Event {
            ts_ns: 1,
            block: None,
            seq: oid,
            oid,
            side,
            px: Px(px),
            kind: EventKind::Remove {
                reason: RemoveReason::Cancel,
            },
            class: Class::Cancel,
        });
    }
    let ioc = |side, px, sz| UnfilledIoc {
        ts_ns: 1,
        side,
        px: Px(px),
        sz: Sz(sz),
    };
    let iocs = [
        ioc(Side::Ask, 100, 7),
        ioc(Side::Bid, 101, 1),
        ioc(Side::Ask, 99, 4),
        ioc(Side::Bid, 101, 1),
        ioc(Side::Ask, 99, 1),
        ioc(Side::Bid, 102, 4),
        ioc(Side::Ask, 98, 2),
    ];
    let scale = Scale {
        px_decimals: 0,
        sz_decimals: 0,
    };
    let r = cancels_before_takers_with_iocs(book, &events, scale, &[], &iocs).unwrap();
    assert_eq!(r.unfilled_iocs_with_twins, 6);
    assert_eq!(r.joint_ioc.fills, 6);
    assert_eq!(r.joint_ioc.orders, 4);
    assert!((r.joint_ioc.size - 11.0).abs() < f64::EPSILON);
    assert!((r.joint_ioc.notional - 1102.0).abs() < f64::EPSILON);
}
