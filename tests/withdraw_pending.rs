//! Venue withdrawals include replacement orders and preserve terminal history.

use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{PRIORITY_FEES_LIVE_NS, SimConfig, Simulator, Status, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, Side, Sz};

fn ask(n: u64) -> Event {
    Event {
        ts_ns: PRIORITY_FEES_LIVE_NS + n,
        block: None,
        seq: n,
        oid: n + 1,
        side: Side::Ask,
        px: Px(101),
        kind: EventKind::Add {
            sz: Sz(10),
            insert_before: None,
        },
        class: Class::Maker,
    }
}

#[test]
fn withdraw_only_outstanding_orders() {
    let events = [ask(0), ask(1), ask(2)];
    let replay = Replay::new(Book::default(), &events, ReplayConfig::default());
    let mut s = Simulator::unverified(replay, SimConfig::default());
    s.step().unwrap().unwrap();
    let filled = s.submit(Side::Bid, Px(101), Sz(1), Tif::Ioc);
    let maker = s.submit(Side::Bid, Px(99), Sz(2), Tif::Alo);
    s.step().unwrap().unwrap();
    assert_eq!(s.order(filled).status, Status::Filled);
    assert_eq!(s.order(maker).status, Status::Resting);
    let prior = *s.order(filled);
    s.cancel(filled);
    let replacement = s.modify(maker, Px(100), Sz(2));
    let pending = s.submit(Side::Bid, Px(101), Sz(3), Tif::Ioc);
    s.cancel(pending);
    assert_eq!(
        s.open_orders().collect::<Vec<_>>(),
        [maker, replacement, pending]
    );
    s.withdraw_all();
    assert_eq!(s.open_orders().count(), 0);
    s.step().unwrap().unwrap();
    for id in [maker, replacement, pending] {
        assert_eq!(s.order(id).status, Status::Canceled);
        assert!(!s.order(id).cancel_missed);
    }
    assert_eq!(*s.order(filled), prior);
    assert_eq!(s.fills().len(), 1);
}

#[test]
fn interrupted_batch_can_still_withdraw_a_delayed_paid_taker() {
    // A duplicate oid stops replay after ranking the IOC but before the
    // end of the batch, when the IOC would normally execute.
    let events = [
        ask(0),
        Event {
            oid: 1,
            class: Class::Taker,
            ..ask(1)
        },
    ];
    let replay = Replay::new(Book::default(), &events, ReplayConfig::default());
    let mut s = Simulator::unverified(replay, SimConfig::default())
        .with_paid_takers([events[1].ts_ns])
        .with_taker_priority(1, []);
    s.step().unwrap().unwrap();
    let id = s.submit(Side::Bid, Px(101), Sz(1), Tif::Ioc);
    assert!(s.step().unwrap().is_err());
    assert_eq!(s.order(id).status, Status::Pending);
    s.withdraw_all();
    assert_eq!(s.order(id).status, Status::Canceled);
    assert_eq!(s.fills(), []);
}

#[test]
fn more_cancels_than_orders_still_withdraw_the_placement() {
    let events = [ask(0)];
    let replay = Replay::new(Book::default(), &events, ReplayConfig::default());
    let mut s = Simulator::unverified(replay, SimConfig::default());
    let id = s.submit(Side::Bid, Px(101), Sz(1), Tif::Ioc);
    s.cancel(id);
    s.cancel(id);
    s.withdraw_all();
    s.step().unwrap().unwrap();
    assert_eq!(s.order(id).status, Status::Canceled);
    assert!(!s.order(id).cancel_missed);
    assert_eq!(s.fills(), []);
}
