//! A small placement sample may share rates with a much longer recording.
use hyperghost::priority::{AloOrder, AloRates, check_placements};
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::{Book, Class, Event, EventKind, Px, Side, Sz};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

#[test]
fn placement_memory_depends_on_the_replay_not_unrelated_rates() {
    let _profile = dhat::Profiler::builder().testing().build();
    let add = |oid, ts_ns, insert_before| Event {
        ts_ns,
        seq: oid,
        block: Some(oid),
        oid,
        side: Side::Bid,
        px: Px(100),
        class: Class::Maker,
        kind: EventKind::Add {
            sz: Sz(1),
            insert_before,
        },
    };
    let events = [
        add(1, 0, None),
        add(2, 300_000_000, None),
        add(3, 400_000_000, Some(2)),
    ];
    let order = AloOrder {
        ts_ns: 400_000_000,
        asset: 5,
        side: Side::Bid,
        px: 100.,
        sz: 1.,
        rate: 10,
        modify: false,
    };
    let mut rates = AloRates::default();
    rates.orders.insert(3, order);
    let measure = |rates: &AloRates| {
        let replay = Replay::new(Book::default(), &events, ReplayConfig::default());
        let start = dhat::HeapStats::get().total_bytes;
        let report = check_placements(replay, rates).unwrap();
        (report, dhat::HeapStats::get().total_bytes - start)
    };
    let (expected, small) = measure(&rates);
    assert_eq!(expected.jumped_exact, 1);
    rates.orders.extend((4..20_004).map(|id| (id, order)));
    let (report, large) = measure(&rates);
    assert_eq!(report, expected);
    assert!(large <= small + 1024, "small {small}, large {large}");
}
