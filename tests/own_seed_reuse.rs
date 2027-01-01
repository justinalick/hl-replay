//! A seed order and its replacement cannot share a send log or a twin.
use hyperghost::own::{OwnConfig, own_orders_unverified, reason};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Scale, Side, Sz};
use std::collections::{HashMap, HashSet};

#[test]
fn repeated_id_at_the_seed_is_also_ambiguous() {
    let mut book = Book::default();
    book.add(1, Side::Bid, Px(100), Sz(2), None).unwrap();
    let cancel = Event {
        ts_ns: 1,
        block: None,
        seq: 1,
        oid: 1,
        side: Side::Bid,
        px: Px(100),
        class: Class::Cancel,
        kind: EventKind::Remove {
            reason: RemoveReason::Cancel,
        },
    };
    for oid in [1, 2] {
        let add = Event {
            ts_ns: 2,
            seq: 2,
            oid,
            class: Class::Maker,
            kind: EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
            ..cancel
        };
        let report = own_orders_unverified(
            &book,
            &[cancel, add],
            hyperghost::replay::ReplayConfig::default(),
            Scale::perp(2),
            &HashSet::from([1, 2]),
            &HashMap::new(),
            None,
            None,
            OwnConfig { max_k: 1 },
        )
        .unwrap();
        if oid == 1 {
            assert_eq!(report.excluded.get(reason::ADDED_TWICE), Some(&1));
            assert_eq!(report.compared, 0);
        } else {
            assert_eq!(report.excluded.get(reason::RESTING_AT_START), Some(&1));
            assert_eq!(report.compared, 1);
        }
    }
}
