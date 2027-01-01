//! Inputs for the next-block score must be available at the previous close.
use hyperghost::predict::{Hit, Models, rows};
use hyperghost::{Book, Class, Event, EventKind, Px, Scale, Side, Sz};

const SECOND: u64 = 1_000_000_000;

fn hit_at(fill_time: u64) -> Hit {
    let mut book = Book::default();
    book.add(1, Side::Bid, Px(99), Sz(1), None).unwrap();
    book.add(2, Side::Ask, Px(101), Sz(1), None).unwrap();
    let add = |ts, oid| Event {
        ts_ns: ts * SECOND,
        seq: oid,
        block: None,
        oid,
        side: Side::Bid,
        px: Px(98),
        kind: EventKind::Add {
            sz: Sz(2),
            insert_before: None,
        },
        class: Class::Maker,
    };
    let mut order = add(65, 4);
    order.px = Px(100);
    let events = [
        add(0, 3),
        order,
        add(70, 5),
        Event {
            ts_ns: fill_time * SECOND,
            seq: 6,
            kind: EventKind::Fill {
                before: Sz(2),
                after: Sz(1),
            },
            class: Class::Taker,
            ..order
        },
        add(150, 7),
    ];
    let mut result = rows(&book, &events, Scale::perp(2), 1).unwrap();
    assert_eq!(result.hits.len(), 1);
    result.hits.pop().unwrap()
}

#[test]
fn changing_next_block_time_cannot_change_a_score_at_this_close() {
    let a = hit_at(71);
    let b = hit_at(80);
    assert_eq!((a.ts_ns, b.ts_ns), (71 * SECOND, 80 * SECOND));
    assert_eq!(a.x.map(f32::to_bits), b.x.map(f32::to_bits));
    assert_eq!((a.age_ns, b.age_ns), (5 * SECOND, 5 * SECOND));
    let model = Models::july_2026("SOL").unwrap();
    let score = |h: &Hit| model.bad_fill_score(&h.x, h.age_ns, 1).unwrap().to_bits();
    assert_eq!(score(&a), score(&b));
}
