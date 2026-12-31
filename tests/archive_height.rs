//! Archive extraction at recording boundaries.
use hyperghost::extract::{Archive, Input, Options, extract};

#[test]
fn final_representable_height_finishes_the_interval() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let books = dir.join("books");
    std::fs::write(&books, r#"[["SOL",[[],[]]]]"#).unwrap();
    let file = dir.join("blocks");
    std::fs::write(
        &file,
        format!(
            r#"{{"block_number":{},"local_time":"2026-01-01T00:00:02","block_time":"2026-01-01T00:00:01","events":[]}}"#,
            u64::MAX
        ) + "\n",
    )
    .unwrap();
    let input = Input {
        checkpoints: vec![(u64::MAX - 1, books.clone()), (u64::MAX, books)],
        diffs: vec![file.clone()],
        fills: vec![file],
        statuses: vec![],
    };
    let options = Options {
        coins: vec!["SOL".into()],
        sz_decimals: [("SOL".into(), 2)].into(),
        ..Options::default()
    };
    let out = dir.join("out");
    let manifest = extract(&input, &options, &out).unwrap();
    assert_eq!(manifest.to_block, u64::MAX);
    assert_eq!(manifest.segments[0].diffs.blocks, 1);
    assert_eq!(Archive::open(out).unwrap().segments().len(), 1);
}
