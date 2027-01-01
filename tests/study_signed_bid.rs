//! Signed boundary bids stay behind every better bid on a sweep.
use hyperghost::study::{UnfilledIoc, cancels_before_takers_with_iocs};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Scale, Side, Sz};

fn check(ioc: bool) {
    let mut book = Book::default();
    let mut events = Vec::new();
    for (oid, px) in [(1, Px(i64::MIN)), (2, Px(100))] {
        book.add(oid, Side::Bid, px, Sz(2), None).unwrap();
        events.push(Event {
            ts_ns: 1,
            block: None,
            seq: oid,
            oid,
            side: Side::Bid,
            px,
            kind: EventKind::Remove {
                reason: RemoveReason::Cancel,
            },
            class: Class::Cancel,
        });
    }
    let sell = UnfilledIoc {
        ts_ns: 1,
        side: Side::Ask,
        px: Px(i64::MIN),
        sz: Sz(1),
    };
    let iocs = if ioc {
        vec![sell]
    } else {
        events.push(Event {
            ts_ns: 1,
            block: None,
            seq: 3,
            oid: 3,
            side: sell.side,
            px: sell.px,
            kind: EventKind::Add {
                sz: sell.sz,
                insert_before: None,
            },
            class: Class::Taker,
        });
        vec![]
    };
    let scale = Scale {
        px_decimals: 0,
        sz_decimals: 0,
    };
    let r = cancels_before_takers_with_iocs(book, &events, scale, &[], &iocs).unwrap();
    assert_eq!(r.joint_ioc.fills, 1);
    assert!((r.joint_ioc.notional - 100.0).abs() < f64::EPSILON);
}
#[test]
fn lowest_bid_sorts_last_for_a_resting_taker() {
    check(false);
}
#[test]
fn lowest_bid_sorts_last_for_an_unfilled_ioc() {
    check(true);
}
