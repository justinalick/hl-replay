//! The study observes events before replay checks the new resting size.
use hyperghost::replay::ReplayError;
use hyperghost::study::cancels_before_takers;
use hyperghost::{Book, Class, Event, EventKind, Px, Scale, Side, Sz};

#[test]
fn only_reductions_are_trades_and_growth_reaches_book_validation() {
    let run = |after| {
        let mut book = Book::default();
        book.add(1, Side::Ask, Px(10), Sz(2), None).unwrap();
        let e = Event {
            ts_ns: 0,
            block: None,
            seq: 4,
            oid: 1,
            side: Side::Ask,
            px: Px(10),
            kind: EventKind::Fill {
                before: Sz(2),
                after: Sz(after),
            },
            class: Class::Taker,
        };
        cancels_before_takers(book, &[e], Scale::perp(2), &[])
    };
    assert!(matches!(run(3), Err(ReplayError::Book { seq: 4, .. })));
    assert_eq!(run(2).unwrap().baseline.fills, 0);
    assert_eq!(run(1).unwrap().baseline.fills, 1);
}
