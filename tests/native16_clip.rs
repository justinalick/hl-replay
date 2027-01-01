//! A clip needs a trusted initial state even when the requested range is empty.
use hyperghost::clip::Clip;
use hyperghost::replay::{Replay, ReplayConfig, ReplayError};
use hyperghost::{Book, Class, Event, EventKind, Px, Scale, Side, Sz};

#[test]
fn an_empty_clip_cannot_export_part_of_a_failed_block() {
    let e = Event {
        ts_ns: 10,
        block: Some(1),
        seq: 0,
        oid: 1,
        side: Side::Ask,
        px: Px(100),
        kind: EventKind::Add {
            sz: Sz(2),
            insert_before: None,
        },
        class: Class::Maker,
    };
    let events = [e, Event { seq: 1, ..e }];
    let mut r = Replay::new(Book::default(), &events, ReplayConfig::default());
    let record = |r: &mut Replay<'_>, end| Clip::record(r, Scale::perp(2), "X", "test", 0, end);
    assert!(record(&mut r, 10).is_ok());
    assert!(r.step().unwrap().is_err());
    assert!(r.book().contains(1));
    for end in [10, 11] {
        assert!(matches!(
            record(&mut r, end),
            Err(ReplayError::ClipLimit(_))
        ));
    }
}
