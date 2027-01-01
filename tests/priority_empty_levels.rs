//! A price waiting for a zero-size removal has no depth.
use hyperghost::priority::{AloOrder, AloRates, Distance, distribution};
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz};

#[test]
fn distance_counts_levels_with_resting_size() {
    for side in [Side::Ask, Side::Bid] {
        let step = if side == Side::Bid { 1 } else { -1 };
        for (live, offset, distance) in [
            (0, 0, Distance::Best),
            (0, 1, Distance::NewBest),
            (0, -1, Distance::L1),
            (1, 0, Distance::L1),
            (1, 1, Distance::Best),
        ] {
            let mut book = Book::default();
            book.add(1, side, Px(100), Sz(1), None).unwrap();
            book.add(2, side, Px(100 + step), Sz(2), None).unwrap();
            let fill = Event {
                ts_ns: 1,
                block: None,
                seq: 1,
                oid: 2,
                side,
                px: Px(100 + step),
                class: Class::Taker,
                kind: EventKind::Fill {
                    before: Sz(2),
                    after: Sz(live),
                },
            };
            let add = Event {
                seq: 2,
                oid: 3,
                px: Px(100 + step * offset),
                class: Class::Maker,
                kind: EventKind::Add {
                    sz: Sz(1),
                    insert_before: None,
                },
                ..fill
            };
            let remove = Event {
                seq: 3,
                kind: EventKind::Remove {
                    reason: if live == 0 {
                        RemoveReason::Fill
                    } else {
                        RemoveReason::Cancel
                    },
                },
                ..fill
            };
            let mut rates = AloRates::default();
            rates.orders.insert(
                3,
                AloOrder {
                    ts_ns: 1,
                    asset: 5,
                    side,
                    px: f64::from(i32::try_from(add.px.0).unwrap()),
                    sz: 1.,
                    rate: 100,
                    modify: false,
                },
            );
            let events = [fill, add, remove];
            let d =
                distribution(Replay::new(book, &events, ReplayConfig::default()), &rates).unwrap();
            assert_eq!(d.by_distance[0].0, distance, "{side:?} {offset}");
        }
    }
}
