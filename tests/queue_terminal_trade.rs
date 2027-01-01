//! A removal marked filled trades only the size still resting.
use hyperghost::{
    Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz, sim::validate_queue_model,
};

#[test]
fn a_terminal_trade_uses_the_remaining_lots_once() {
    let mut book = Book::default();
    book.add(1, Side::Bid, Px(100), Sz(5), None).unwrap();
    let event = |kind| Event {
        ts_ns: 10,
        seq: 0,
        block: None,
        oid: 1,
        side: Side::Bid,
        px: Px(100),
        class: Class::Taker,
        kind,
    };
    let done = event(EventKind::Remove {
        reason: RemoveReason::Fill,
    });
    let fill = |after| {
        event(EventKind::Fill {
            before: Sz(5),
            after: Sz(after),
        })
    };
    for (stream, n) in [
        (vec![done], 1),
        (vec![fill(3), done], 2),
        (vec![fill(0), done], 1),
        (vec![fill(5), done], 1),
    ] {
        let v = validate_queue_model(&book, &stream).unwrap();
        assert_eq!(
            (v.orders, v.trades, v.anomalies, v.mismatch_count),
            (1, n, 0, 0),
            "{stream:?}"
        );
    }
    let canceled = event(EventKind::Remove {
        reason: RemoveReason::Cancel,
    });
    let v = validate_queue_model(&book, &[fill(5), canceled]).unwrap();
    assert_eq!((v.orders, v.trades), (0, 0));
    book.add(2, Side::Bid, Px(100), Sz(1), None).unwrap();
    let v = validate_queue_model(&book, &[Event { oid: 2, ..done }]).unwrap();
    assert_eq!(
        (v.orders, v.trades, v.anomalies, v.mismatch_count),
        (1, 1, 1, 1)
    );
}
