//! Invalid historical fills return the same error as applying them to the book.
use hyperghost::{
    Book, BookError, Class, Event, EventKind, Px, Side, Sz, sim::validate_queue_model,
};

#[test]
fn validate_before_counting_historical_lots() {
    let mut book = Book::default();
    book.add(3, Side::Ask, Px(11), Sz(2), None).unwrap();
    let fill = |before, after| Event {
        ts_ns: 10,
        seq: 0,
        block: None,
        oid: 3,
        side: Side::Ask,
        px: Px(11),
        class: Class::Taker,
        kind: EventKind::Fill {
            before: Sz(before),
            after: Sz(after),
        },
    };
    for stream in [vec![fill(2, 3)], vec![fill(2, 1), fill(u64::MAX, 0)]] {
        assert!(matches!(
            validate_queue_model(&book, &stream),
            Err(BookError::BadFill { oid: 3, .. })
        ));
    }
    let report = validate_queue_model(&book, &[fill(2, 1), fill(1, 0)]).unwrap();
    assert_eq!((report.trades, report.mismatch_count), (2, 0));
}
