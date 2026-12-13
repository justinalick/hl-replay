//! M3 cancels-before-takers study on the committed fixture.

use hl_replay::study::{DEFAULT_HORIZONS_NS, cancels_before_takers};

#[allow(missing_docs, dead_code)]
mod common;

#[test]
fn study_is_deterministic_and_bounded() {
    let f = common::load();
    let (scale, j) = (f.scale, f.reconciled());
    let run = || {
        cancels_before_takers(
            j.seeded_book().unwrap(),
            &j.events,
            scale,
            &DEFAULT_HORIZONS_NS,
        )
        .unwrap()
    };
    let r = run();
    assert_eq!(r, run());
    println!("{r:#?}");
    assert_eq!(r.anomalies, 0);
    assert_eq!((r.blocks, r.batches), (1776, 1782));
    assert!(r.cancels_with_takers <= r.cancels);
    // A cancel that moves to a random point among the takers is exposed to
    // a subset of what it sees when it moves after all of them.
    assert!(r.random.fills <= r.after_all.fills);
    assert!(r.random.size <= r.after_all.size + 1e-9);
    // Sharing trades among all twins cannot hand out more than was traded,
    // nor more than each twin alone would get.
    assert!(r.after_all_joint.size <= r.baseline.size + 1e-9);
    assert!(r.after_all_joint.size <= r.after_all.size + 1e-9);
    assert!(r.after_all.size > 0.0);
}
