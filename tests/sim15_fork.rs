//! Extending taker history in one fork must leave the others unaffected.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{PRIORITY_FEES_LIVE_NS, RankedTaker, SimConfig, Simulator, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, Side, Sz};

#[test]
fn forks_keep_independent_taker_history() {
    let add = Event {
        seq: 1,
        ts_ns: PRIORITY_FEES_LIVE_NS,
        oid: 1,
        px: Px(100),
        side: Side::Ask,
        block: None,
        class: Class::Maker,
        kind: EventKind::Add {
            sz: Sz(5),
            insert_before: None,
        },
    };
    let take = Event {
        seq: 2,
        ts_ns: add.ts_ns + 10,
        class: Class::Taker,
        kind: EventKind::Fill {
            before: Sz(5),
            after: Sz(2),
        },
        ..add
    };
    let first = [add];
    let replay = Replay::new(Book::default(), &first, ReplayConfig::default());
    let cfg = SimConfig {
        impact: true,
        ..SimConfig::default()
    };
    let past = RankedTaker {
        ts_ns: add.ts_ns,
        last_seq: add.seq,
        rate: None,
    };
    let mut s = Simulator::unverified(replay, cfg)
        .with_paid_takers([add.ts_ns])
        .with_taker_priority(10, [past]);
    s.step().unwrap().unwrap();
    let id = s.submit(Side::Bid, Px(100), Sz(5), Tif::Ioc);
    let original = s.clone().suspend().unwrap();
    let mut paid = original.clone();
    paid.add_paid_takers([take.ts_ns]);
    let mut ranked = original.clone();
    ranked.add_ranked_takers([RankedTaker {
        ts_ns: take.ts_ns,
        last_seq: take.seq,
        rate: Some(20),
    }]);
    let next = [take];
    for (carry, expected) in [
        (paid, 2),
        (ranked, 2),
        (original, 5),
        (s.suspend().unwrap(), 5),
    ] {
        let mut sim = Simulator::resume(carry, &next);
        sim.step().unwrap().unwrap();
        assert_eq!(sim.order(id).filled, Sz(expected));
    }
}
