//! Queue-value sample boundaries and placement timing on a sparse tape.

use hyperghost::queue_value::{Config, Mark, Placement, run, run_with_schedule};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz};

fn config() -> Config {
    Config {
        start_ns: 100,
        every_ns: 10,
        last_ns: 40,
        horizons_ns: vec![0, 10, 20],
    }
}

fn add(ts_ns: u64, side: Side) -> Event {
    Event {
        ts_ns,
        block: None,
        seq: ts_ns,
        oid: ts_ns,
        side,
        px: if side == Side::Bid { Px(100) } else { Px(102) },
        kind: EventKind::Add {
            sz: Sz(2),
            insert_before: None,
        },
        class: Class::Maker,
    }
}

fn fill(order: Event, ts_ns: u64) -> Event {
    Event {
        ts_ns,
        seq: ts_ns,
        class: Class::Taker,
        kind: EventKind::Fill {
            before: Sz(2),
            after: Sz(1),
        },
        ..order
    }
}

#[test]
fn prestart_blocks_do_not_trigger_instant_zero() {
    let events = [add(90, Side::Bid)];
    assert_eq!(run(Book::default(), &events, &config()).unwrap(), []);
    let (_, schedule) = run_with_schedule(Book::default(), &events, &config()).unwrap();
    assert_eq!(schedule, []);
}

fn placement(
    instant_ns: u64,
    placed_ns: u64,
    placed_block: u64,
    twins: usize,
    marks: [Option<Mark>; 3],
) -> Placement {
    Placement {
        instant_ns,
        placed_ns,
        placed_block,
        twins,
        marks: marks.into(),
    }
}

fn mark(marked_ns: u64, marked_block: u64, has_mid: bool) -> Mark {
    Mark {
        marked_ns,
        marked_block,
        has_mid,
    }
}

#[test]
fn exact_start_uses_post_block_book_without_prestart_fills() {
    let bid = add(90, Side::Bid);
    let events = [bid, fill(bid, 95), add(100, Side::Ask)];
    let (twins, schedule) = run_with_schedule(Book::default(), &events, &config()).unwrap();
    // Replay ordinals include both blocks that precede the scheduled start.
    assert_eq!(
        schedule,
        [placement(0, 0, 2, 4, [Some(mark(0, 2, true)), None, None])]
    );
    assert_eq!(twins.len(), 4);
    for t in twins {
        assert_eq!(t.total, if t.side == Side::Bid { Sz(1) } else { Sz(2) });
        assert_eq!(t.fill_ns, None);
        assert_eq!(t.mids, [Some(101.), None, None]);
    }
}

#[test]
fn gaps_coalesce_placements_but_not_horizons() {
    let bid = add(100, Side::Bid);
    let events = [bid, add(135, Side::Ask), fill(bid, 136)];
    let cfg = config();
    let (twins, schedule) = run_with_schedule(Book::default(), &events, &cfg).unwrap();
    assert_eq!(twins, run(Book::default(), &events, &cfg).unwrap());
    let at_gap = Some(mark(35, 1, true));
    assert_eq!(
        schedule,
        [
            placement(0, 0, 0, 2, [Some(mark(0, 0, false)), at_gap, at_gap]),
            placement(10, 35, 1, 4, [at_gap, at_gap, at_gap]),
            placement(20, 35, 1, 4, [at_gap, at_gap, None]),
            placement(30, 35, 1, 4, [at_gap, None, None])
        ]
    );
    // No block reaches instant 40. Three earlier instants share block 1.
    let mut lags = Vec::new();
    let mut exposure = Vec::new();
    let mut lateness = Vec::new();
    for p in &schedule {
        lags.push(p.placed_ns - p.instant_ns);
        for (&horizon, closing) in cfg.horizons_ns.iter().zip(&p.marks) {
            let due = p.instant_ns + horizon;
            exposure.push(due.saturating_sub(p.placed_ns));
            lateness.push(closing.as_ref().map(|m| m.marked_ns - due));
        }
    }
    assert_eq!(lags, [0, 25, 15, 5]);
    assert_eq!(exposure, [0, 10, 20, 0, 0, 0, 0, 0, 5, 0, 5, 15]);
    assert_eq!(
        lateness,
        [
            Some(0),
            Some(25),
            Some(15),
            Some(25),
            Some(15),
            Some(5),
            Some(15),
            Some(5),
            None,
            Some(5),
            None,
            None,
        ]
    );
    assert_eq!(twins.len(), 2 + 3 * 4);
    let front = |instant| {
        twins
            .iter()
            .find(|t| t.instant_ns == instant && t.side == Side::Bid && !t.back)
            .unwrap()
    };
    let mid = Some(101.);
    assert_eq!(front(0).mids, [None, mid, mid]);
    assert_eq!(front(10).mids, [mid, mid, mid]);
    assert_eq!(front(20).mids, [mid, mid, None]);
    assert_eq!(front(30).mids, [mid, None, None]);
    assert_eq!(front(10).fill_ns, None);
    assert_eq!(front(20).fill_ns, Some(36));
    assert!(!front(20).filled_by(&cfg, 1));
    assert!(front(30).filled_by(&cfg, 1));
}

#[test]
fn empty_book_still_records_each_reached_instant() {
    let bid = add(90, Side::Bid);
    let cancel = Event {
        ts_ns: 110,
        seq: 110,
        class: Class::Cancel,
        kind: EventKind::Remove {
            reason: RemoveReason::Cancel,
        },
        ..bid
    };
    let (twins, schedule) = run_with_schedule(Book::default(), &[bid, cancel], &config()).unwrap();
    assert_eq!(twins, []);
    let empty = Some(mark(10, 1, false));
    assert_eq!(
        schedule,
        [
            placement(0, 10, 1, 0, [empty, empty, None]),
            placement(10, 10, 1, 0, [empty, None, None])
        ]
    );
}

#[test]
fn equal_timestamps_keep_the_first_mark_and_allow_a_later_block_to_fill() {
    let bid = Event {
        block: Some(51),
        ..add(110, Side::Bid)
    };
    let hit = Event {
        block: Some(52),
        seq: 111,
        ..fill(bid, 110)
    };
    let cfg = config();
    let events = [bid, hit];
    let (twins, schedule) = run_with_schedule(Book::default(), &events, &cfg).unwrap();
    assert_eq!(twins, run(Book::default(), &events, &cfg).unwrap());
    let first = Some(mark(10, 0, false));
    assert_eq!(
        schedule,
        [
            placement(0, 10, 0, 2, [first, first, None]),
            placement(10, 10, 0, 2, [first, None, None])
        ]
    );
    // The 10 ns horizon closed on block 0, but the 20 ns horizon kept
    // this twin live. The legacy fill cutoff compares timestamps only.
    let front = twins.iter().find(|t| t.instant_ns == 0 && !t.back).unwrap();
    assert_eq!(front.total, Sz(2));
    assert_eq!(front.fill_ns, Some(10));
    assert!(front.filled_by(&cfg, 1));
    assert_eq!(front.mids, [None, None, None]);
}

#[test]
fn each_horizon_uses_the_first_eligible_block_even_after_the_last_placement() {
    let cfg = Config {
        horizons_ns: vec![2, 9, 17],
        last_ns: 20,
        ..config()
    };
    let events = [
        add(96, Side::Bid),
        add(103, Side::Ask),
        add(116, Side::Bid),
        add(120, Side::Ask),
        add(137, Side::Bid),
    ];
    let (twins, schedule) = run_with_schedule(Book::default(), &events, &cfg).unwrap();
    assert_eq!(schedule.len(), 3);
    // One event per block here. Search from the beginning for each
    // deadline independently of the production per-horizon cursors.
    let first = |offset| {
        let (index, event) = events
            .iter()
            .enumerate()
            .find(|(_, e)| e.ts_ns >= cfg.start_ns + offset)
            .unwrap();
        (event.ts_ns - cfg.start_ns, u64::try_from(index).unwrap())
    };
    for (p, instant) in schedule.iter().zip([0, 10, 20]) {
        assert_eq!(p.instant_ns, instant);
        assert_eq!((p.placed_ns, p.placed_block), first(instant));
        assert_eq!(
            p.twins,
            twins.iter().filter(|t| t.instant_ns == instant).count()
        );
        assert_eq!(p.marks.len(), cfg.horizons_ns.len());
        for (&h, &actual) in cfg.horizons_ns.iter().zip(&p.marks) {
            let (ns, block) = first(instant + h);
            assert_eq!(actual, Some(mark(ns, block, true)));
        }
    }
}

#[test]
fn a_reused_anchor_does_not_move_a_twin_that_stayed() {
    let bid = add(100, Side::Bid);
    let cancel = Event {
        ts_ns: 101,
        seq: 101,
        class: Class::Cancel,
        kind: EventKind::Remove {
            reason: RemoveReason::Cancel,
        },
        ..bid
    };
    for oid in [102, bid.oid] {
        let replacement = Event {
            oid,
            ..add(102, Side::Bid)
        };
        let jump = Event {
            kind: EventKind::Add {
                sz: Sz(2),
                insert_before: Some(oid),
            },
            ..add(103, Side::Bid)
        };
        let events = [bid, cancel, replacement, jump, fill(jump, 104)];
        let twins = run(Book::default(), &events, &config()).unwrap();
        // The jump passes only the replacement. The original front twin
        // stayed, so a trade on the jumper would first fill that twin.
        assert_eq!(twins[0].fill_ns, Some(4), "replacement {oid}");
    }
}
