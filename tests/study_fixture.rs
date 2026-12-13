//! M3 cancels-before-takers study on the committed fixture.

use hl_replay::study::{Arm, DEFAULT_HORIZONS_NS, Report, cancels_before_takers};

#[allow(missing_docs, dead_code)]
mod common;

fn run() -> Report {
    let f = common::load();
    let (scale, j) = (f.scale, f.reconciled());
    cancels_before_takers(
        j.seeded_book().unwrap(),
        &j.events,
        scale,
        &DEFAULT_HORIZONS_NS,
    )
    .unwrap()
}

#[test]
fn study_is_deterministic_and_bounded() {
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

fn close(got: f64, want: f64, tolerance: f64) -> bool {
    (got - want).abs() < tolerance
}

/// Every number the study prints for the fixture. A change to the replay,
/// the queue model or the study that moves one of them shows here.
#[test]
fn the_fixture_numbers_are_pinned() {
    let r = run();
    assert_eq!((r.cancels, r.cancels_with_takers), (82_085, 58_185));
    // Orders, fills, size in BTC, then the side-balanced markout in bps at
    // the end of the block and 1 s, 10 s and 60 s later.
    let pinned = |a: &Arm, orders: u64, fills: u64, size: f64, bps: [f64; 4]| {
        (a.orders, a.fills) == (orders, fills)
            && close(a.size, size, 1e-6)
            && (0..4).all(|h| close(a.side_balanced_bps(h).unwrap(), bps[h], 5e-5))
    };
    let bps = [0.3140, 0.0871, 1.4694, 3.1013];
    assert!(pinned(&r.after_all, 388, 2151, 117.855, bps), "{r:#?}");
    let bps = [0.0693, -0.2602, 0.9687, 2.1511];
    assert!(pinned(&r.random, 221, 1129, 45.4609, bps), "{r:#?}");
    let bps = [0.2352, -0.0425, 0.9018, 2.3689];
    assert!(
        pinned(&r.after_all_joint, 181, 503, 20.397_33, bps),
        "{r:#?}"
    );
    let bps = [0.1940, -0.5585, 2.4589, 2.3674];
    assert!(pinned(&r.baseline, 2245, 3253, 255.535_22, bps), "{r:#?}");
}
