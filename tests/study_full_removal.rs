//! A terminal trade can remove the remaining lots directly.
use hyperghost::study::cancels_before_takers;
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Scale, Side, Sz};

#[test]
fn a_filling_removal_matches_an_explicit_last_print() {
    let event = |seq, oid, px, kind, class| Event {
        ts_ns: 1,
        block: None,
        seq,
        oid,
        side: Side::Bid,
        px: Px(px),
        kind,
        class,
    };
    let add = EventKind::Add {
        sz: Sz(2),
        insert_before: None,
    };
    let run = |explicit, reason| {
        let mut stream = vec![
            event(1, 10, 100, add, Class::Maker),
            event(2, 11, 99, add, Class::Maker),
            event(
                3,
                10,
                100,
                EventKind::Remove {
                    reason: RemoveReason::Cancel,
                },
                Class::Cancel,
            ),
        ];
        if explicit {
            stream.push(event(
                4,
                11,
                99,
                EventKind::Fill {
                    before: Sz(2),
                    after: Sz(0),
                },
                Class::Taker,
            ));
        }
        stream.push(event(5, 11, 99, EventKind::Remove { reason }, Class::Taker));
        cancels_before_takers(Book::default(), &stream, Scale::perp(2), &[0]).unwrap()
    };
    let trade = run(false, RemoveReason::Fill);
    assert_eq!(trade.after_all_joint.fills, 1);
    assert_eq!(trade.baseline.fills, 1);
    assert_eq!(trade.post_only.fills, 1);
    assert_eq!(trade, run(true, RemoveReason::Fill));
    let canceled = run(false, RemoveReason::SystemCancel(12));
    assert_eq!(canceled.baseline.fills, 0);
    assert_eq!(canceled.after_all_joint.fills, 0);
}
