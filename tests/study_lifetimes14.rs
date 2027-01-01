//! Counts are per resting lifetime, including makers and cancellation twins.
use hyperghost::study::cancels_before_takers;
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Scale, Side, Sz};

#[test]
fn replacing_filled_and_cancelled_orders_can_reuse_their_ids() {
    let run = |offset| {
        let mut stream = Vec::new();
        for ts_ns in 0..2 {
            let mut push = |oid, px, kind, class| {
                stream.push(Event {
                    ts_ns,
                    block: None,
                    seq: stream.len() as u64,
                    oid: oid + ts_ns * offset,
                    side: Side::Bid,
                    px: Px(px),
                    kind,
                    class,
                });
            };
            let add = EventKind::Add {
                sz: Sz(2),
                insert_before: None,
            };
            push(1, 100, add, Class::Maker);
            push(2, 99, add, Class::Maker);
            push(
                1,
                100,
                EventKind::Remove {
                    reason: RemoveReason::Cancel,
                },
                Class::Cancel,
            );
            for before in [2, 1] {
                push(
                    2,
                    99,
                    EventKind::Fill {
                        before: Sz(before),
                        after: Sz(before - 1),
                    },
                    Class::Taker,
                );
            }
            push(
                2,
                99,
                EventKind::Remove {
                    reason: RemoveReason::Fill,
                },
                Class::Taker,
            );
        }
        cancels_before_takers(Book::default(), &stream, Scale::perp(2), &[]).unwrap()
    };
    for offset in [10, 0] {
        let r = run(offset);
        for arm in [
            &r.baseline,
            &r.post_only,
            &r.after_all,
            &r.after_all_joint,
            &r.joint_ioc,
        ] {
            assert_eq!((arm.orders, arm.fills), (2, 4), "offset = {offset}");
        }
    }
}
