//! Priority applies to actual latency, including at the block counter boundary.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{PRIORITY_FEES_LIVE_NS, SimConfig, Simulator, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, Side, Sz};
use std::num::NonZeroU64;

#[test]
fn ioc_lead_is_applied_before_saturation() {
    for (interval, latency, want) in [
        (100_000_000, u64::MAX, u64::MAX),
        (50_000_000, u64::MAX, u64::MAX - 4),
        (100_000_000, 10, 10),
        (100_000_000, 2, 4),
    ] {
        let events: Vec<_> = (0..4)
            .map(|seq| Event {
                ts_ns: PRIORITY_FEES_LIVE_NS + interval * seq,
                block: None,
                seq,
                oid: seq + 1,
                side: Side::Ask,
                px: Px(101),
                kind: EventKind::Add {
                    sz: Sz(1),
                    insert_before: None,
                },
                class: Class::Maker,
            })
            .collect();
        let replay = Replay::new(Book::default(), &events, ReplayConfig::default());
        let mut sim = Simulator::unverified(
            replay,
            SimConfig {
                latency: NonZeroU64::new(latency).unwrap(),
                ..Default::default()
            },
        )
        .with_taker_priority(80_000, []);
        for _ in 0..4 {
            sim.step().unwrap().unwrap();
        }
        // Four blocks have elapsed. The 360 ms gain is three or seven blocks.
        let id = sim.submit(Side::Bid, Px(101), Sz(1), Tif::Ioc);
        assert_eq!(sim.order(id).live_block, want);
        let gtc = sim.submit(Side::Bid, Px(101), Sz(1), Tif::Gtc);
        assert_eq!(sim.order(gtc).live_block, sim.effective_block());
    }
}
