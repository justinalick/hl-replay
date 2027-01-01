//! Multi-market checkpoint loads retain the requested order and each scale.
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Loaded, Market, NodeFiles, Source, Window};

#[test]
fn one_checkpoint_supplies_independent_market_slots() {
    let root = tempfile::tempdir().unwrap();
    let checkpoint = root.path().join("snapshot");
    let line = root.path().join("blocks");
    std::fs::write(
        &checkpoint,
        r#"[["BTC",[[],[]]],["SOL",[[{"side":"B","oid":1,"limitPx":"12","sz":"1.23"}],[]]]]"#,
    )
    .unwrap();
    std::fs::write(
        &line,
        r#"{"block_number":101,"block_time":"2026-12-16T00:00:00","events":[]}"#,
    )
    .unwrap();
    let files = NodeFiles {
        diffs: vec![line.clone()],
        fills: vec![line],
        checkpoints: vec![checkpoint; 2],
        heights: Some(vec![101, 100]),
        ..Default::default()
    };
    let request = [Market::perp("SOL", 2), Market::perp("BTC", 3)];
    let loaded = files.load_many(&request, Window::default()).unwrap();
    assert_eq!(loaded.len(), request.len());
    for (m, result) in request.iter().zip(loaded) {
        result.verify(ReplayConfig::default()).unwrap();
        let single = files.load(m, Window::default()).unwrap();
        let Loaded::Node { checkpoints, data } = result else {
            panic!()
        };
        let Loaded::Node {
            checkpoints: expected,
            ..
        } = single
        else {
            panic!()
        };
        assert_eq!(checkpoints, expected);
        assert_eq!(data.coin, m.coin);
    }
    for bad in [Market::perp("SOL", 1), Market::perp("ABSENT", 2)] {
        assert!(
            files
                .load_many(&[Market::perp("BTC", 3), bad], Window::default())
                .is_err()
        );
    }
}
