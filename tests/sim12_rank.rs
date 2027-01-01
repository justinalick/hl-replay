//! Repeated and changing IOC rates in a single paid batch.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{PRIORITY_FEES_LIVE_NS, RankedTaker, SimConfig, Simulator, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, Side, Sz};

#[test]
fn repeated_rates_keep_their_own_arrival_positions() {
    let ts_ns = PRIORITY_FEES_LIVE_NS + 1;
    let ask = Event {
        ts_ns: ts_ns - 1,
        block: None,
        seq: 0,
        oid: 1,
        side: Side::Ask,
        px: Px(100),
        kind: EventKind::Add {
            sz: Sz(9),
            insert_before: None,
        },
        class: Class::Maker,
    };
    let mut events = vec![ask];
    let mut ranks = Vec::new();
    for (seq, rate) in [(1, 50), (2, 20), (3, 5)] {
        let after = 9 - 2 * seq;
        events.push(Event {
            ts_ns,
            seq,
            class: Class::Taker,
            kind: EventKind::Fill {
                before: Sz(after + 2),
                after: Sz(after),
            },
            ..ask
        });
        ranks.push(RankedTaker {
            ts_ns,
            last_seq: seq,
            rate: Some(rate),
        });
    }
    let replay = Replay::new(Book::default(), &events, ReplayConfig::default());
    let mut sim = Simulator::unverified(replay, SimConfig::default())
        .with_paid_takers([ts_ns])
        .with_taker_priority(50, ranks);
    sim.step().unwrap().unwrap();
    let ids = [50, 50, 51, 51, 20, 20, 50].map(|rate| {
        sim.set_taker_rate(rate);
        sim.submit(Side::Bid, Px(100), Sz(9), Tif::Ioc)
    });
    sim.step().unwrap().unwrap();
    assert_eq!(ids.map(|id| sim.order(id).filled.0), [7, 7, 9, 9, 5, 5, 7]);
    let order: Vec<_> = sim.fills().iter().map(|f| f.id).collect();
    assert_eq!(
        order,
        [ids[2], ids[3], ids[0], ids[1], ids[6], ids[4], ids[5]]
    );
}
