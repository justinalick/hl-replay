//! Compare the paid tail against a list in queue order on both sides.
use hyperghost::priority::{AloOrder, AloRates, check_placements};
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::{Book, Class, Event, EventKind, Px, Side, Sz};

#[test]
fn paid_orders_stop_at_the_last_order_they_do_not_outbid() {
    for side in [Side::Bid, Side::Ask] {
        let add = |oid, ts_ns, anchor| Event {
            ts_ns,
            seq: oid,
            oid,
            side,
            px: Px(100),
            block: None,
            class: Class::Maker,
            kind: EventKind::Add {
                sz: Sz(1),
                insert_before: anchor,
            },
        };
        for rate in [1, 2, 3, 4] {
            let mut events = vec![add(0, 1, None)];
            let mut rates = AloRates::default();
            for (oid, r) in [(1, 3), (2, 2), (3, 1), (4, rate)] {
                let ts_ns = if oid == 4 { 500_000_001 } else { 300_000_001 };
                let anchor = (oid == 4)
                    .then(|| (1..=3).find(|id| 4 - id < rate))
                    .flatten();
                events.push(add(oid, ts_ns, anchor));
                rates.orders.insert(
                    oid,
                    AloOrder {
                        ts_ns,
                        asset: 5,
                        side,
                        px: 100.,
                        sz: 1.,
                        rate: r,
                        modify: false,
                    },
                );
            }
            let p = check_placements(
                Replay::new(Book::default(), &events, ReplayConfig::default()),
                &rates,
            )
            .unwrap();
            assert_eq!((p.exact, p.paid, p.exact_uncut), (1, 1, 1));
            assert_eq!(p.jumped_exact, u64::from(rate > 1));
        }
    }
}
