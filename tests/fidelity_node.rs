//! The held-out test on node data (`examples/holdout_node.rs`): the bundled
//! SOL node fixture has no order statuses, so its cancels are of unknown
//! reason and only `candidates_with(.., true)` can hold them out.

use hyperghost::fidelity::{self, HoldoutOpts};
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Loaded, Market, NodeDir, Source, Window};

const NODE: &str = "tests/fixtures/node";

#[test]
fn node_window_holds_out_with_its_own_replay_settings() {
    let loaded = NodeDir::new(NODE, NODE)
        .load(&Market::perp("SOL", 2), Window::default())
        .unwrap();
    let Loaded::Node { data, .. } = &loaded else {
        panic!("node data")
    };
    let paid = data.paid_taker_blocks.clone();
    let replay = loaded
        .verify(ReplayConfig::default())
        .unwrap()
        .into_replay();
    let (start, events) = (replay.book().clone(), replay.events());

    let strict = fidelity::candidates(events);
    let loose = fidelity::candidates_with(events, true);
    assert!(loose.eligible.len() > strict.eligible.len());

    let picked = fidelity::sample(&loose.eligible, 7, 2000);
    let opts = HoldoutOpts {
        paid_takers: Some(paid),
        assume_window_adds_paid: false,
        first_in_block: false,
        alo_rates: None,
        twin_rate: None,
        replay: replay.config(),
    };
    let base = fidelity::holdout_with(&start, events, &picked, &opts).unwrap();
    assert_eq!(base.len(), picked.len());
    // The default replay settings check block heights, which node data
    // (one coin, most blocks empty) fails.
    assert!(fidelity::holdout(&start, events, &picked).is_err());
    let pess = fidelity::holdout_with(
        &start,
        events,
        &picked,
        &HoldoutOpts {
            assume_window_adds_paid: true,
            ..opts.clone()
        },
    )
    .unwrap();
    let first = fidelity::holdout_with(
        &start,
        events,
        &picked,
        &HoldoutOpts {
            first_in_block: true,
            ..opts
        },
    )
    .unwrap();
    // Assuming every in-window add paid only puts more ahead of a twin.
    let sum = |v: &[fidelity::HeldOut]| v.iter().map(|h| h.twin_filled.0).sum::<u64>();
    assert!(sum(&pess) <= sum(&base));
    // First in its block, a post-only twin is never worse placed.
    for (b, f) in base.iter().zip(&first) {
        assert!(f.twin_filled >= b.twin_filled, "oid {}", b.oid);
    }
}
