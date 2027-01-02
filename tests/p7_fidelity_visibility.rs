//! Visibility follows the queue placement across same-block replacements.

use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz, fidelity};

fn sweep(side: Side, replacement: u64, last_height: u64) -> Vec<Event> {
    let add = EventKind::Add {
        sz: Sz(2),
        insert_before: None,
    };
    let fill = EventKind::Remove {
        reason: RemoveReason::Fill,
    };
    let cancel = EventKind::Remove {
        reason: RemoveReason::Cancel,
    };
    [
        (10, 1, add, Class::Maker),
        (10, 2, add, Class::Maker),
        // Modify the order ahead of 2. Its replacement now rests behind 2.
        (11, 1, cancel, Class::Maker),
        (11, replacement, add, Class::Maker),
        (11, 2, fill, Class::Taker),
        (last_height, replacement, fill, Class::Taker),
    ]
    .into_iter()
    .enumerate()
    .map(|(seq, (height, oid, kind, class))| Event {
        ts_ns: 100,
        block: Some(height),
        seq: seq as u64,
        oid,
        side,
        px: Px(100),
        kind,
        class,
    })
    .collect()
}

fn check(replacement: u64, last_height: u64, expected: u64) {
    for side in [Side::Bid, Side::Ask] {
        let events = sweep(side, replacement, last_height);
        let book = Book::default();
        assert!(fidelity::candidates(&events).eligible.contains(&2));
        let held = fidelity::holdout(&book, &events, &[2]).unwrap();
        assert_eq!(held[0].filled, Sz(2));
        assert_eq!(held[0].exact_filled, Sz(expected));
        assert_eq!(
            fidelity::visible_fills(&book, &events, &[2]).unwrap()[&2],
            expected
        );
    }
}

#[test]
fn replacement_loses_its_old_place() {
    check(1, 11, 2);
}

#[test]
fn fresh_id_and_later_height_controls() {
    check(3, 11, 2);
    check(1, 12, 0);
    check(3, 12, 0);
}

#[test]
fn a_jump_after_a_partial_fill_only_stays_ahead_until_it_leaves() {
    let mut events = sweep(Side::Bid, 1, 11);
    let partial = Event {
        kind: EventKind::Fill {
            before: Sz(2),
            after: Sz(1),
        },
        ..events[4]
    };
    let jump = Event {
        kind: EventKind::Add {
            sz: Sz(2),
            insert_before: Some(2),
        },
        ..events[3]
    };
    let first = events[1];
    let ahead_fill = events[5];
    events.splice(..3, [first, partial, jump, ahead_fill]);
    for (seq, event) in events.iter_mut().enumerate() {
        event.seq = seq as u64;
    }
    let book = Book::default();
    let visible = |end| fidelity::visible_fills(&book, &events[..end], &[2]).unwrap()[&2];
    // The jump trades ahead. Even after it rejoins, only its later
    // trade behind the held order can make either lot visible.
    assert_eq!(visible(4), 0);
    assert_eq!(visible(6), 0);
    assert_eq!(visible(7), 2);
}
