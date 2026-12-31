//! Archive extraction at recording boundaries.
use hyperghost::extract::{Archive, Input, Options, extract};

#[test]
fn repeated_market_names_do_not_create_duplicate_checkpoint_books() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let books = dir.join("books");
    std::fs::write(&books, r#"[["SOL",[[],[]]],["BTC",[[],[]]]]"#).unwrap();
    let file = dir.join("blocks");
    std::fs::write(
        &file,
        concat!(
            r#"{"block_number":1,"local_time":"2026-01-01T00:00:02","block_time":"2026-01-01T00:00:01","events":[]}"#,
            "\n"
        ),
    )
    .unwrap();
    let input = Input {
        checkpoints: vec![(0, books.clone()), (1, books)],
        diffs: vec![file.clone()],
        fills: vec![file],
        statuses: vec![],
    };
    let options = Options {
        coins: vec!["SOL".into(), "BTC".into(), "SOL".into()],
        sz_decimals: [("SOL".into(), 2), ("BTC".into(), 5)].into(),
        ..Options::default()
    };
    let out = dir.join("out");
    let manifest = extract(&input, &options, &out).unwrap();
    assert_eq!(manifest.coins, ["SOL", "BTC"]);
    let archive = Archive::open(out).unwrap();
    assert_eq!(archive.verify(None).unwrap().len(), 2);
}
