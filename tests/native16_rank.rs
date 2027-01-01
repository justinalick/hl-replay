//! Node heights can share a clock, while fee ranks refer to a specific event.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{PRIORITY_FEES_LIVE_NS, RankedTaker, SimConfig, Simulator, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, Side, Sz};

#[test]
fn an_ioc_is_not_outranked_by_a_later_block() {
    let ts_ns = PRIORITY_FEES_LIVE_NS + 1;
    let ask = Event {
        ts_ns: ts_ns - 1,
        seq: 0,
        block: Some(1),
        oid: 4,
        side: Side::Ask,
        px: Px(100),
        class: Class::Maker,
        kind: EventKind::Add {
            sz: Sz(9),
            insert_before: None,
        },
    };
    let fill = |seq| Event {
        ts_ns,
        seq,
        block: Some(seq + 1),
        class: Class::Taker,
        kind: EventKind::Fill {
            before: Sz(11 - 2 * seq),
            after: Sz(9 - 2 * seq),
        },
        ..ask
    };
    let events = [ask, fill(1), fill(2)];
    for (rate, wanted) in [(20, 9), (10, 7), (5, 7)] {
        let ranks = [(1, 10), (2, 30)].map(|(last_seq, fee)| RankedTaker {
            ts_ns,
            last_seq,
            rate: Some(fee),
        });
        let replay = Replay::new(Book::default(), &events, ReplayConfig::default());
        let mut sim = Simulator::unverified(replay, SimConfig::default())
            .with_paid_takers([ts_ns])
            .with_taker_priority(rate, ranks);
        sim.step().unwrap().unwrap();
        let a = sim.submit(Side::Bid, Px(100), Sz(9), Tif::Ioc);
        sim.step().unwrap().unwrap();
        assert_eq!(sim.order(a).filled, Sz(wanted));
        let b = sim.submit(Side::Bid, Px(100), Sz(9), Tif::Ioc);
        sim.step().unwrap().unwrap();
        assert_eq!(sim.order(b).filled, Sz(5));
    }
}
