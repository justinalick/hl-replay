//! A reused ID must not inherit a previous order's exclusion or erase its mismatch.
use hyperghost::{
    Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz, sim::validate_queue_model,
};

fn row(oid: u64, kind: EventKind) -> Event {
    Event {
        ts_ns: 3,
        seq: 1,
        block: Some(1),
        oid,
        side: Side::Bid,
        px: Px(99),
        class: Class::Taker,
        kind,
    }
}
const ADD: EventKind = EventKind::Add {
    sz: Sz(2),
    insert_before: None,
};
const FILL: EventKind = EventKind::Fill {
    before: Sz(2),
    after: Sz(0),
};
const DONE: EventKind = EventKind::Remove {
    reason: RemoveReason::Fill,
};
const STOP: EventKind = EventKind::Remove {
    reason: RemoveReason::SystemCancel(12),
};

#[test]
fn exclude_only_the_affected_lifetime() {
    let mut start = Book::default();
    start.add(1, Side::Bid, Px(99), Sz(2), None).unwrap();
    for (first, last) in [
        (vec![STOP], vec![FILL, DONE]),
        (vec![FILL, DONE], vec![STOP]),
    ] {
        let events: Vec<_> = first
            .into_iter()
            .chain([ADD])
            .chain(last)
            .map(|k| row(1, k))
            .collect();
        let v = validate_queue_model(&start, &events).unwrap();
        assert_eq!(
            (v.orders, v.trades, v.excluded, v.mismatch_count),
            (1, 1, 1, 0)
        );
    }
}
#[test]
fn preserve_earlier_trades_and_owed_lots_until_the_block_closes() {
    let mut events = vec![
        row(2, ADD),
        row(1, ADD),
        row(1, FILL),
        row(1, DONE),
        row(1, ADD),
    ];
    let check = |events: &[Event]| {
        let v = validate_queue_model(&Book::default(), events).unwrap();
        (
            v.orders,
            v.trades,
            v.excluded,
            v.mismatch_count,
            v.anomalies,
        )
    };
    assert_eq!(check(&events), (1, 1, 0, 1, 1));
    events.extend([row(2, STOP), row(1, FILL), row(1, DONE)]);
    assert_eq!(check(&events), (2, 2, 1, 0, 0));
}
