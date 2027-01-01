//! A merged study retains twins across batch boundaries within a block.
use hyperghost::study::priority_rules;
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Scale, Side, Sz};

#[test]
fn match_time_cancels_settle_only_within_the_same_block() {
    let run = |window, second| {
        let mut book = Book::default();
        for oid in 1..=3 {
            book.add(oid, Side::Bid, Px(100), Sz(2), None).unwrap();
        }
        let event = |seq, ts_ns, oid, kind, class| Event {
            ts_ns,
            block: None,
            seq,
            oid,
            side: Side::Bid,
            px: Px(100),
            kind,
            class,
        };
        let events = [
            event(
                0,
                1,
                2,
                EventKind::Remove {
                    reason: RemoveReason::Cancel,
                },
                Class::Cancel,
            ),
            event(
                1,
                1,
                3,
                EventKind::Fill {
                    before: Sz(2),
                    after: Sz(1),
                },
                Class::Taker,
            ),
            event(
                2,
                second,
                4,
                EventKind::Add {
                    sz: Sz(1),
                    insert_before: None,
                },
                Class::Maker,
            ),
            event(
                3,
                second,
                1,
                EventKind::Remove {
                    reason: RemoveReason::SystemCancel(12),
                },
                Class::Taker,
            ),
        ];
        let r = priority_rules(book, &events, Scale::perp(2), &[], &[], window).unwrap();
        (
            r.after_all.fills,
            r.after_all_joint.fills,
            r.joint_ioc.fills,
            r.anomalies,
        )
    };
    assert_eq!(run(1, 1), (0, 0, 0, 1));
    assert_eq!(run(2, 2), (0, 0, 0, 1));
    assert_eq!(run(2, 1), (1, 1, 1, 0));
}

#[test]
fn a_later_print_cannot_release_more_than_its_own_size() {
    use hyperghost::study::UnfilledIoc;
    let mut book = Book::default();
    for (oid, px, sz) in [
        (1, 100, 1),
        (2, 100, 3),
        (3, 100, 2),
        (4, 99, 4),
        (5, 98, 1),
        (7, 99, 4),
    ] {
        book.add(oid, Side::Bid, Px(px), Sz(sz), None).unwrap();
    }
    let event = |seq, oid, px, kind, class| Event {
        ts_ns: 1,
        block: None,
        seq,
        oid,
        side: Side::Bid,
        px: Px(px),
        kind,
        class,
    };
    let cancel = EventKind::Remove {
        reason: RemoveReason::Cancel,
    };
    let print = EventKind::Remove {
        reason: RemoveReason::Fill,
    };
    let events = [
        event(0, 2, 100, cancel, Class::Cancel),
        event(1, 4, 99, cancel, Class::Cancel),
        event(2, 7, 99, cancel, Class::Cancel),
        event(3, 3, 100, print, Class::Taker),
        event(
            4,
            6,
            97,
            EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
            Class::Maker,
        ),
        event(5, 5, 98, print, Class::Taker),
        event(
            6,
            1,
            100,
            EventKind::Remove {
                reason: RemoveReason::SystemCancel(12),
            },
            Class::Taker,
        ),
    ];
    let ioc = UnfilledIoc {
        ts_ns: 1,
        side: Side::Ask,
        px: Px(100),
        sz: Sz(2),
    };
    let scale = Scale {
        px_decimals: 0,
        sz_decimals: 0,
    };
    let r = priority_rules(book, &events, scale, &[], &[ioc], 2).unwrap();
    // Only the single lot at 98 can reach the twins at 99. The first
    // twin's reserved two lots must shrink after its IOC fill.
    assert!((r.joint_ioc.notional - 399.0).abs() < f64::EPSILON);
}
