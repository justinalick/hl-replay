//! The final merged window may be shorter than requested.
use hyperghost::study::priority_rules;
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Scale, Side, Sz};

#[test]
fn report_unexplained_trades_in_a_partial_final_window() {
    let mut book = Book::default();
    for oid in 1..=3 {
        book.add(oid, Side::Bid, Px(100), Sz(2), None).unwrap();
    }
    let event = |seq, oid, kind, class| Event {
        ts_ns: 1,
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
            2,
            EventKind::Remove {
                reason: RemoveReason::Cancel,
            },
            Class::Cancel,
        ),
        event(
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
            3,
            EventKind::Fill {
                before: Sz(1),
                after: Sz(0),
            },
            Class::Taker,
        ),
    ];
    for window in [1, 2, 8] {
        let report =
            priority_rules(book.clone(), &events, Scale::perp(2), &[], &[], window).unwrap();
        assert_eq!(report.anomalies, 1);
        assert_eq!(report.after_all_joint.fills, 0);
    }
}
