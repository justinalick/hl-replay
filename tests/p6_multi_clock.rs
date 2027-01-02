//! Reassembling partially replayed markets must preserve the tie breaker.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::{Book, Class, Event, EventKind, Market, MultiReplay, Px, Side, Sz};

fn add(ts_ns: u64, block: Option<u64>) -> Event {
    Event {
        ts_ns,
        block,
        seq: ts_ns,
        oid: ts_ns,
        side: Side::Bid,
        px: Px(100),
        class: Class::Maker,
        kind: EventKind::Add {
            sz: Sz(1),
            insert_before: None,
        },
    }
}

fn trace(first: Option<u64>, split: bool, resume: bool) -> Vec<usize> {
    let a = [add(3, Some(4))];
    let b = [add(3, Some(3))];
    // The source can regain heights before the cut.
    let c = [add(1, first), add(2, Some(2))];
    let parts = [("A", &a[..]), ("B", &b[..]), ("C", &c[..])]
        .into_iter()
        .map(|(coin, events)| {
            let mut replay = Replay::new(Book::default(), events, ReplayConfig::default());
            if resume && coin == "C" {
                replay.run(|_, _| {}).unwrap();
                replay = Replay::resume(replay.suspend().unwrap(), &[]);
            }
            (Market::perp(coin, 2), replay)
        })
        .collect();
    let mut multi = MultiReplay::new(parts).unwrap();
    let mut order = Vec::new();
    if split {
        for _ in 0..2 {
            order.push(multi.step().unwrap().unwrap().market);
        }
        multi = MultiReplay::new(multi.into_parts()).unwrap();
    }
    multi.run(|_, _, b| order.push(b.market)).unwrap();
    order
}

#[test]
fn rebuilding_after_heightless_input_preserves_market_order() {
    let expected = trace(None, false, false);
    assert_eq!(expected, [2, 2, 0, 1]);
    assert_eq!(trace(None, true, false), expected);
}

#[test]
fn empty_resume_remembers_prior_time_order() {
    assert_eq!(trace(None, false, true), [0, 1]);
}

#[test]
fn all_numbered_inputs_keep_height_priority() {
    assert_eq!(trace(Some(1), true, false), [2, 2, 1, 0]);
    assert_eq!(trace(Some(1), false, true), [1, 0]);
}
