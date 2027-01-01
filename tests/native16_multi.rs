//! A stopped multi-market merge cannot successfully complete on retry.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::{Book, Class, Event, EventKind, Market, MultiReplay, Px, Side, Sz};
#[test]
fn a_repeat_run_reports_the_original_market_error() {
    let e = Event {
        ts_ns: 1,
        block: Some(1),
        seq: 0,
        oid: 1,
        side: Side::Ask,
        px: Px(100),
        kind: EventKind::Add {
            sz: Sz(2),
            insert_before: None,
        },
        class: Class::Maker,
    };
    let bad = [e, Event { seq: 1, ..e }];
    let good = [Event {
        ts_ns: 2,
        block: Some(2),
        ..e
    }];
    let mut multi = MultiReplay::new(vec![
        (
            Market::perp("A", 2),
            Replay::new(Book::default(), &good, ReplayConfig::default()),
        ),
        (
            Market::perp("B", 2),
            Replay::new(Book::default(), &bad, ReplayConfig::default()),
        ),
    ])
    .unwrap();
    let err = multi.run(|_, _, _| unreachable!()).unwrap_err();
    assert_eq!(err.market, 1);
    assert!(multi.step().is_none());
    assert_eq!(multi.run(|_, _, _| unreachable!()), Err(err));
    assert_eq!(multi.replay_at(0).blocks_done(), 0);
}
