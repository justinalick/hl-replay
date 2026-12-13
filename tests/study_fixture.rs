//! M3 cancels-before-takers study on the committed fixture.

use std::path::Path;

use hl_replay::Scale;
use hl_replay::oxford::{self, Joined, diff::parse_diffs};
use hl_replay::reconcile::replay_oxford;
use hl_replay::study::{DEFAULT_HORIZONS_NS, cancels_before_takers};

const DIR: &str = "tests/fixtures/oxford";

fn joined(scale: Scale) -> Joined {
    let diffs =
        oxford::read_gz(&Path::new(DIR).join("btc_20251201_00_book_diffs.jsonl.gz")).unwrap();
    let stats =
        oxford::read_gz(&Path::new(DIR).join("btc_20251201_00_order_statuses.bin.gz")).unwrap();
    let statuses = oxford::parse_statuses(&stats).unwrap();
    let joined = oxford::join(
        &parse_diffs(&diffs, "BTC", scale).unwrap(),
        &statuses,
        scale,
    );
    replay_oxford(&joined, &statuses, scale).unwrap_or_else(|v| panic!("{v}"));
    joined
}

#[test]
fn study_is_deterministic_and_bounded() {
    let scale = Scale::for_coin("BTC").unwrap();
    let j = joined(scale);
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
    assert_eq!(r.batches, 2699);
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
