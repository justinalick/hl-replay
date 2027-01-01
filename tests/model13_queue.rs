//! Prediction queues must respect priority and be rebuilt after each block.
use hyperghost::predict::{FEATURES, rows};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Scale, Side, Sz};

#[test]
#[allow(clippy::cast_possible_truncation)]
fn positions_are_frozen_at_placement_and_again_before_the_fill() {
    let mut book = Book::default();
    book.add(1, Side::Bid, Px(99), Sz(1), None).unwrap();
    book.add(2, Side::Ask, Px(101), Sz(1), None).unwrap();
    let add = |seconds, oid, insert_before| Event {
        ts_ns: seconds * 1_000_000_000_u64,
        seq: oid,
        block: None,
        oid,
        side: Side::Bid,
        px: Px(100),
        kind: EventKind::Add {
            sz: Sz(1),
            insert_before,
        },
        class: Class::Maker,
    };
    let mut tape = vec![add(0_u64, 3, None)];
    tape.extend((4..=131).map(|id| add(70, id, None)));
    // A priority order jumps the queue after the original placements.
    tape.push(add(71, 132, Some(3)));
    tape.extend([132].into_iter().chain(3..=131).map(|id| Event {
        class: Class::Taker,
        kind: EventKind::Remove {
            reason: RemoveReason::Fill,
        },
        ..add(72, id, None)
    }));
    tape.push(add(150, 133, None));
    let rows = rows(
        &book,
        &tape,
        Scale {
            px_decimals: 0,
            sz_decimals: 0,
        },
        1,
    )
    .unwrap();
    assert_eq!((rows.placed.len(), rows.hits.len()), (129, 130));
    let ahead = FEATURES.iter().position(|n| *n == "ahead").unwrap();
    let expected = |lots: u32| (f64::from(lots * 100).ln_1p() as f32).to_bits();
    for (p, n) in rows.placed.iter().zip((1..=128).chain([0])) {
        assert_eq!(p.x[ahead].to_bits(), expected(n));
    }
    for (h, n) in rows.hits.iter().zip(0..130) {
        assert_eq!(h.x[ahead].to_bits(), expected(n));
    }
}
