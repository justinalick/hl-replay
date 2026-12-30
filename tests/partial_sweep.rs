//! Match-time removals can be published after a sweep through the next price.
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{Flow, SimConfig, Simulator, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz};

#[test]
fn deferred_partial_fill_leaves_the_remainder_of_a_sweep_for_the_next_order() {
    let (shared, _) = run(Flow::Shared, true);
    assert_eq!(shared, [3, 1]);
}

#[test]
fn deferred_and_immediate_fills_match_for_a_single_maker() {
    let (_, shared) = run(Flow::Shared, false);
    assert_eq!(shared, [Sz(1), Sz(2)]);
    assert_eq!(shared, run(Flow::PerOrder, false).1);
}

fn run(flow: Flow, second: bool) -> ([u64; 2], Vec<Sz>) {
    let event = |ts_ns, seq, oid, px, kind| Event {
        ts_ns,
        block: None,
        seq,
        oid,
        side: Side::Bid,
        px: Px(px),
        kind,
        class: Class::Taker,
    };
    let add = |sz| EventKind::Add {
        sz: Sz(sz),
        insert_before: None,
    };
    let events = [
        event(1, 1, 10, 99, add(4)),
        event(2, 2, 11, 100, add(2)),
        event(
            3,
            3,
            11,
            100,
            EventKind::Remove {
                reason: RemoveReason::Fill,
            },
        ),
        event(
            3,
            4,
            10,
            99,
            EventKind::Fill {
                before: Sz(4),
                after: Sz(2),
            },
        ),
        event(
            3,
            5,
            1,
            100,
            EventKind::Remove {
                reason: RemoveReason::SystemCancel(12),
            },
        ),
    ];
    let mut book = Book::default();
    book.add(1, Side::Bid, Px(100), Sz(1), None).unwrap();
    let replay = Replay::new(book, &events, ReplayConfig::default());
    let mut s = Simulator::unverified(
        replay,
        SimConfig {
            flow,
            ..SimConfig::default()
        },
    );
    let x = s.submit(Side::Bid, Px(100), Sz(3), Tif::Alo);
    let y = second.then(|| s.submit(Side::Bid, Px(100), Sz(3), Tif::Alo));
    while let Some(b) = s.step() {
        b.unwrap();
    }
    assert_eq!(s.anomalies(), 0);
    let filled = y.map_or(0, |id| {
        assert_eq!(s.queue_position(id).unwrap().remaining, Sz(2));
        s.order(id).filled.0
    });
    (
        [s.order(x).filled.0, filled],
        s.fills()
            .iter()
            .filter(|f| f.id == x)
            .map(|f| f.sz)
            .collect(),
    )
}
