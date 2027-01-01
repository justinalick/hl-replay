//! A price-taking order may reuse the identifier of an earlier maker.
use hyperghost::study::cancels_before_takers;
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Scale, Side, Sz};

#[test]
fn a_reused_id_does_not_inherit_post_only_status() {
    let row = |seq, kind, class| Event {
        ts_ns: 1,
        block: None,
        seq,
        oid: 7,
        side: Side::Bid,
        px: Px(100),
        kind,
        class,
    };
    let add = EventKind::Add {
        sz: Sz(2),
        insert_before: None,
    };
    let cases = [(Class::Maker, 1), (Class::Taker, 0)];
    for (class, expected) in cases {
        let stream = [
            row(0, add, Class::Maker),
            row(
                1,
                EventKind::Remove {
                    reason: RemoveReason::SystemCancel(12),
                },
                Class::Maker,
            ),
            row(2, add, class),
            row(
                3,
                EventKind::Fill {
                    before: Sz(2),
                    after: Sz(1),
                },
                Class::Taker,
            ),
        ];
        let report = cancels_before_takers(Book::default(), &stream, Scale::perp(2), &[0]).unwrap();
        assert_eq!(report.baseline.fills, 1);
        assert_eq!(report.post_only.fills, expected);
    }
}
