//! A diagnostic can be asked about a reused ID across disjoint lifetimes.
use hyperghost::book::BookError;
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz, fidelity};

fn total(first: u64) -> Result<u64, BookError> {
    let mut events = Vec::new();
    for (height, size) in [(1, first), (2, 1)] {
        for (oid, px, sz) in [(1, 100, size), (2, 99, 1)] {
            let add = Event {
                block: Some(height),
                ts_ns: height,
                oid,
                seq: events.len() as u64,
                side: Side::Bid,
                px: Px(px),
                class: Class::Maker,
                kind: EventKind::Add {
                    sz: Sz(sz),
                    insert_before: None,
                },
            };
            events.push(add);
            events.push(Event {
                seq: add.seq + 1,
                class: Class::Taker,
                kind: EventKind::Remove {
                    reason: RemoveReason::Fill,
                },
                ..add
            });
        }
    }
    Ok(fidelity::visible_fills(&Book::default(), &events, &[1])?[&1])
}

#[test]
fn visible_totals_do_not_wrap_when_ids_return() {
    assert_eq!(total(u64::MAX - 1).unwrap(), u64::MAX);
    assert!(matches!(total(u64::MAX), Err(BookError::Capacity)));
}
