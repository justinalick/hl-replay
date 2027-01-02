//! The initial emptiness check alone cannot reserve an output directory.
use hyperghost::extract::{Archive, Input, Options, extract};
use std::{fs, sync::Barrier, thread};

#[test]
fn simultaneous_extracts_have_a_single_writer() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let books = dir.join("books");
    fs::write(&books, r#"[["SOL",[[],[]]],["BTC",[[],[]]]]"#).unwrap();
    let blocks = dir.join("blocks");
    fs::write(&blocks, r#"{"block_number":1,"local_time":"2026-01-01T00:00:02","block_time":"2026-01-01T00:00:01","events":[]}"#).unwrap();
    let mut input = Input {
        checkpoints: vec![(0, books.clone()), (1, books)],
        diffs: vec![blocks.clone()],
        fills: vec![blocks],
        statuses: vec![],
    };
    // Give both writers time to finish checking the output during planning.
    input.checkpoints = input
        .checkpoints
        .iter()
        .cycle()
        .take(4096)
        .cloned()
        .collect();
    for empty in [true, false] {
        let out = dir.join(empty.to_string());
        if empty {
            fs::create_dir(&out).unwrap();
        }
        let barrier = Barrier::new(2);
        let run = |coin: &str| {
            let options = Options {
                coins: vec![coin.into()],
                sz_decimals: [(coin.into(), 2)].into(),
                ..Options::default()
            };
            barrier.wait();
            extract(&input, &options, &out)
        };
        let (a, b) = thread::scope(|scope| {
            let other = scope.spawn(|| run("SOL"));
            (run("BTC"), other.join().unwrap())
        });
        assert_ne!(a.is_ok(), b.is_ok(), "expected a single successful extract");
        let archive = Archive::open(&out).unwrap();
        assert_eq!(archive.manifest, a.or(b).unwrap());
        archive.verify(None).unwrap();
    }
}
