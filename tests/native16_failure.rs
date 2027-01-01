//! A stopped replay and a successful empty replay both have no next step.
use hyperghost::priority::{AloRates, check_placements, distribution};
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{SimConfig, Simulator};
use hyperghost::strategy::{NoOp, Runner};
use hyperghost::{Book, Class, Event, EventKind, Px, Side, Sz};

fn add(seq: u64, oid: u64) -> Event {
    Event {
        ts_ns: 1,
        block: Some(1),
        seq,
        oid,
        side: Side::Ask,
        px: Px(100),
        kind: EventKind::Add {
            sz: Sz(2),
            insert_before: None,
        },
        class: Class::Maker,
    }
}

#[test]
fn a_partial_block_does_not_become_a_successful_run() {
    let events = [add(0, 1), add(1, 1)];
    let mut replay = Replay::new(Book::default(), &events, ReplayConfig::default());
    let err = replay.run(|_, _| unreachable!()).unwrap_err();
    assert!(replay.book().contains(1));
    assert!(replay.step().is_none());
    assert_eq!(replay.run(|_, _| unreachable!()), Err(err));
    assert!(replay.suspend().is_none());
}

#[test]
fn a_retry_cannot_certify_a_strategy_after_a_gap() {
    let events = [
        add(0, 1),
        Event {
            block: Some(3),
            ..add(1, 2)
        },
    ];
    let replay = Replay::new(Book::default(), &events, ReplayConfig::default());
    let mut runner = Runner::new(Simulator::unverified(replay, SimConfig::default()), NoOp);
    let err = runner.run().unwrap_err();
    assert!(runner.step().is_none());
    assert_eq!(runner.run(), Err(err));
}

#[test]
fn priority_reports_cannot_count_a_failed_replay_as_empty() {
    let events = [add(0, 1), add(1, 1)];
    let mut replay = Replay::new(Book::default(), &events, ReplayConfig::default());
    let err = replay.step().unwrap().unwrap_err();
    let rates = AloRates::default();
    assert_eq!(distribution(replay.clone(), &rates).unwrap_err(), err);
    assert_eq!(check_placements(replay, &rates).unwrap_err(), err);
}

#[test]
fn clean_exhaustion_stays_successful() {
    let events = [add(0, 1)];
    let mut replay = Replay::new(Book::default(), &events, ReplayConfig::default());
    assert_eq!(replay.run(|_, _| {}), Ok(1));
    assert_eq!(replay.run(|_, _| unreachable!()), Ok(1));
    assert!(replay.suspend().is_some());
}
