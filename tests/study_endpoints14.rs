//! An interior quote is not an observation of either endpoint.
use hyperghost::study::cancels_before_takers;
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Scale, Side, Sz};

#[test]
fn study_mids_do_not_fill_missing_boundary_quotes_from_other_blocks() {
    let row = |seq, side, oid, px, kind| Event {
        ts_ns: seq,
        block: None,
        seq,
        oid,
        side,
        px: Px(px),
        kind,
        class: Class::Maker,
    };
    let add = EventKind::Add {
        sz: Sz(1),
        insert_before: None,
    };
    let events = [
        row(0, Side::Bid, 1, 100, add),
        row(1, Side::Ask, 2, 120, add),
        row(
            2,
            Side::Ask,
            2,
            120,
            EventKind::Remove {
                reason: RemoveReason::Cancel,
            },
        ),
    ];
    let run = |events: &[Event]| {
        cancels_before_takers(Book::default(), events, Scale::perp(6), &[])
            .unwrap()
            .mid_first_last
    };
    assert_eq!(run(&events[..1]), (0.0, 0.0));
    assert_eq!(run(&events[..2]), (0.0, 110.0));
    assert_eq!(run(&events), (0.0, 0.0));
}
