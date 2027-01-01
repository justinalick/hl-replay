//! Attaching after warm-up must use the clock already observed by Replay.
use hyperghost::delays::{Action, Delays, Sample};
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{SimConfig, Simulator, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, Side, Sz};
use std::num::NonZeroU64;

fn ticks() -> Vec<Event> {
    (0..12)
        .map(|seq| Event {
            ts_ns: seq * 20_000_000,
            block: Some(seq),
            seq,
            oid: seq,
            side: Side::Ask,
            px: Px(100),
            class: Class::Maker,
            kind: EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
        })
        .collect()
}

#[test]
fn delayed_orders_draw_at_the_last_completed_block() {
    let events = ticks();
    let n = |x| NonZeroU64::new(x).unwrap();
    let log = [(0, 2), (1_000_000_000, 5)].map(|(sent_ns, delay)| Sample {
        sent_ns,
        action: Action::PostOnly,
        blocks: n(delay),
    });
    let d = Delays::measured(log, n(20_000_000), [Some(n(1)), None, Some(n(1))]).unwrap();
    for seed in 0..16 {
        let expected = 1 + d.draw(seed, events[1].ts_ns, Action::PostOnly).get();
        for split in [false, true] {
            let mut r = Replay::new(
                Book::default(),
                if split { &events[..2] } else { &events },
                ReplayConfig::default(),
            );
            for _ in 0..2 {
                r.step().unwrap().unwrap();
            }
            if split {
                r = Replay::resume(r.suspend().unwrap(), &events[2..]);
            }
            let mut s = Simulator::unverified(r, SimConfig::default()).with_delays(d.clone(), seed);
            let id = s.submit(Side::Bid, Px(99), Sz(1), Tif::Alo);
            while let Some(b) = s.step() {
                b.unwrap();
            }
            assert_eq!(
                s.order(id).live_block,
                expected,
                "split {split}, seed {seed}"
            );
        }
    }
}

#[test]
fn paid_ioc_uses_known_intervals_after_warmup() {
    let events = ticks();
    let mut r = Replay::new(Book::default(), &events, ReplayConfig::default());
    r.step().unwrap().unwrap();
    r.step().unwrap().unwrap();
    let cfg = SimConfig {
        latency: NonZeroU64::new(4).unwrap(),
        ..SimConfig::default()
    };
    let mut s = Simulator::unverified(r, cfg).with_taker_priority(10_000, []);
    let id = s.submit(Side::Bid, Px(100), Sz(1), Tif::Ioc);
    // One basis point gains two full intervals of 20 ms.
    assert_eq!(s.order(id).live_block, 3);
}
