//! Exclusions can empty a latency study. All summaries and replay checks remain.
use hyperghost::own::{OwnConfig, own_orders_unverified, reason};
use hyperghost::{Book, Class, Event, EventKind, Px, Scale, Side, Sz};
use std::collections::{HashMap, HashSet};
#[test]
fn empty_sample_keeps_k_rows_and_validates_the_input() {
    let add = |oid, ts_ns| Event {
        ts_ns,
        oid,
        seq: oid,
        block: None,
        side: Side::Bid,
        px: Px(5),
        class: Class::Maker,
        kind: EventKind::Add {
            sz: Sz(1),
            insert_before: None,
        },
    };
    let run = |ts| {
        own_orders_unverified(
            &Book::default(),
            &[add(1, 1), add(2, ts)],
            hyperghost::replay::ReplayConfig::default(),
            Scale::perp(2),
            &HashSet::from([2]),
            &HashMap::new(),
            None,
            None,
            OwnConfig { max_k: 6 },
        )
    };
    let r = run(2).unwrap();
    assert_eq!(r.excluded.get(reason::TOO_LATE), Some(&1));
    assert_eq!(r.by_k.len(), 6);
    assert_eq!(r.best_k, None);
    for (k, row) in (1..=6).zip(&r.by_k) {
        assert_eq!((row.k, row.orders), (k, 0));
    }
    assert!(run(0).is_err());
}
