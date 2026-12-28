//! `live::demo::Demo` plays the bundled node fixtures as a fake node, and
//! live mode follows it to the closing checkpoint.

use std::path::Path;
use std::time::{Duration, Instant};

use hyperghost::Scale;
use hyperghost::live::demo::Demo;
use hyperghost::live::{Health, Live};

fn follow(fixture: &str, market: (&str, Scale), statuses: bool) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture);
    let mut demo = Demo::start(&dir, 2_000.0).unwrap();
    let (first, last) = demo.blocks();
    let mut live = Live::open(demo.config(&[market])).unwrap();
    let end = Instant::now() + Duration::from_secs(120);
    let mut notes = Vec::new();
    live.run(Some(end), |l, p| {
        notes.extend(p.notes.iter().map(ToString::to_string));
        !(l.head().is_some_and(|h| h.0 == last)
            && matches!(l.health(), Health::Serving { verified } if *verified == last))
    })
    .unwrap();
    assert!(demo.finished());
    assert_eq!(demo.written(), last);
    assert_eq!(
        live.health(),
        &Health::Serving { verified: last },
        "{first}..{last}: {notes:?}"
    );
    assert!(live.book(market.0).is_some());
    // What the statuses said of the orders in the book is part of the
    // memory reported, where statuses are read.
    assert_eq!(live.has_statuses(), statuses);
    let held = live.memory().find(|p| p.0 == "order_statuses");
    assert_eq!(held.is_some_and(|p| p.1 > 0), statuses, "{held:?}");
    demo.stop().unwrap();
    let root = demo.root().to_owned();
    drop(demo);
    assert!(!root.exists());
}

#[test]
fn the_sol_fixture_plays_to_its_closing_checkpoint() {
    follow("tests/fixtures/node", ("SOL", Scale::perp(2)), false);
}

#[test]
fn the_hip3_fixture_plays_with_order_statuses() {
    follow(
        "tests/fixtures/node_hip3",
        ("xyz:GOLD", Scale::perp(4)),
        true,
    );
}
