//! A fee window extending beyond the timestamp range is still open at the last tick.
use hyperghost::{
    Book, Class, Event, EventKind, Px, Side, Sz,
    replay::{Replay, ReplayConfig},
    sim::{Queue, SimConfig, Simulator, Tif},
};

#[test]
fn priority_age_is_counted_in_whole_milliseconds_at_the_clock_limit() {
    let at = u64::MAX;
    let start = at - at % 1_000_000;
    let event = |oid, ts_ns| Event {
        oid,
        seq: oid,
        block: Some(oid),
        ts_ns,
        side: Side::Bid,
        px: Px(3),
        class: Class::Maker,
        kind: EventKind::Add {
            sz: Sz(1),
            insert_before: None,
        },
    };
    for (age, young) in [(399_000_000, true), (400_000_000, false)] {
        let mut q = Queue::join_back(&Book::default(), Side::Bid, Px(3), Sz(1))
            .placed_without_fee(start - age)
            .assume_window_adds_paid();
        q.on_event(&Book::default(), &event(2, at));
        assert_eq!(q.ahead(), Sz(u64::from(young)));
        let events = [event(1, start - age), event(2, at)];
        let mut sim = Simulator::unverified(
            Replay::new(Book::default(), &events, ReplayConfig::default()),
            SimConfig::default(),
        )
        .with_alo_priority(1, rustc_hash::FxHashMap::default());
        sim.step().unwrap().unwrap();
        let id = sim.submit(Side::Bid, Px(3), Sz(1), Tif::Alo);
        sim.step().unwrap().unwrap();
        assert_eq!(
            sim.priority_effect(id),
            Some((Sz(1 + u64::from(young)), Sz(0)))
        );
    }
}
