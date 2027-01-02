//! After a cancel burst, only survivors should see the incoming sweep.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{Flow, SimConfig, Simulator, Status, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz};

#[test]
fn sparse_dense_and_complete_bursts_keep_the_right_queues() {
    let events = [0, 1, 2, 3].map(|seq| Event {
        ts_ns: seq / 2 + 1,
        seq,
        block: None,
        oid: seq % 2 + 1,
        side: if seq % 2 == 0 { Side::Bid } else { Side::Ask },
        px: if seq % 2 == 0 { Px(90) } else { Px(110) },
        class: if seq < 2 { Class::Maker } else { Class::Taker },
        kind: if seq < 2 {
            EventKind::Add {
                sz: Sz(128),
                insert_before: None,
            }
        } else {
            EventKind::Remove {
                reason: RemoveReason::Fill,
            }
        },
    });
    for flow in [Flow::Shared, Flow::PerOrder] {
        for count in [0, 1, 3, 8, 12, 96, 127, 128] {
            let replay = Replay::new(Book::default(), &events, ReplayConfig::default());
            let mut sim = Simulator::unverified(
                replay,
                SimConfig {
                    flow,
                    ..SimConfig::default()
                },
            );
            let mut ids: Vec<_> = (0..128)
                .map(|i| {
                    let side = if i % 4 == 0 { Side::Ask } else { Side::Bid };
                    let px = if side == Side::Ask { 101 } else { 99 + i % 2 };
                    sim.submit(side, Px(px), Sz(1), Tif::Alo)
                })
                .collect();
            sim.step().unwrap().unwrap();
            ids.sort_by_key(|id| (id.0 * 73) % 128);
            for &id in &ids[..count] {
                sim.cancel(id);
                sim.cancel(id);
            }
            sim.step().unwrap().unwrap();
            for (i, &id) in ids.iter().enumerate() {
                let o = sim.order(id);
                assert_eq!(o.cancel_missed, i < count);
                assert_eq!(
                    o.status,
                    if i < count {
                        Status::Canceled
                    } else {
                        Status::Filled
                    }
                );
            }
            assert_eq!(sim.fills().len(), ids.len() - count);
            assert_eq!(sim.open_orders().count(), 0);
        }
    }
}
