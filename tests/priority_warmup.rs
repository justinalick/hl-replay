//! Warm-up for placement comparisons starts when the replay begins.
use hyperghost::priority::{AloOrder, AloRates, check_placements};
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz};

fn sample(start: u64, end: u64, seed: bool) -> u64 {
    let mut book = Book::default();
    let mut event = Event {
        ts_ns: start,
        block: Some(1),
        seq: 1,
        oid: 1,
        side: Side::Bid,
        px: Px(100),
        class: Class::Maker,
        kind: EventKind::Add {
            sz: Sz(2),
            insert_before: None,
        },
    };
    if seed {
        book.apply(&event).unwrap();
        event.class = Class::Cancel;
        event.kind = EventKind::Remove {
            reason: RemoveReason::Cancel,
        };
    }
    let second = Event {
        ts_ns: end,
        block: Some(2),
        seq: 2,
        oid: 2,
        class: Class::Maker,
        kind: EventKind::Add {
            sz: Sz(1),
            insert_before: None,
        },
        ..event
    };
    let mut rates = AloRates::default();
    rates.orders.insert(
        2,
        AloOrder {
            ts_ns: end,
            asset: 5,
            side: Side::Bid,
            px: 100.,
            sz: 1.,
            rate: 100,
            modify: false,
        },
    );
    let events = [event, second];
    let p = check_placements(Replay::new(book, &events, ReplayConfig::default()), &rates).unwrap();
    assert_eq!(p.exact, p.paid);
    p.paid
}

#[test]
fn a_cancel_starts_the_observation_window_too() {
    for seed in [false, true] {
        assert_eq!(sample(10, 400_000_009, seed), 0);
        assert_eq!(sample(10, 400_000_010, seed), 1);
    }
}

#[test]
fn the_last_timestamp_does_not_complete_a_short_warmup() {
    assert_eq!(sample(u64::MAX - 20, u64::MAX, false), 0);
}
