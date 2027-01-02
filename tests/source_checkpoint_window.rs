//! Replay of a listed market can start after a checkpoint that predates it.
use flate2::{Compression, write::GzEncoder};
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Market, NodeDir, NodeFiles, Source, Window};
use std::fs;
use std::io::Write;
use std::path::Path;

const BOTH: &str = r#"[["SOL",[[],[]]],["BTC",[[],[]]]]"#;
const BTC: &str = r#"[["BTC",[[],[]]]]"#;

fn snapshot(path: &Path, h: u64, books: &str) {
    let mut gz = GzEncoder::new(fs::File::create(path).unwrap(), Compression::fast());
    write!(gz, "[{h},{books}]").unwrap();
    gz.finish().unwrap();
}

#[test]
fn only_the_seed_and_selected_checks_need_the_markets() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cks = root.join("checkpoints");
    fs::create_dir(&cks).unwrap();
    let old = cks.join("123455.json.gz");
    let seed = cks.join("123456.json.gz");
    let end = cks.join("123457.json.gz");
    let future = cks.join("123458.json.gz");
    snapshot(&old, 123_455, BTC);
    snapshot(&seed, 123_456, BOTH);
    snapshot(&end, 123_457, BOTH);
    snapshot(&future, 123_458, BTC);
    for s in ["raw_book_diffs", "fills"] {
        fs::write(
            root.join(format!("node_{s}.jsonl")),
            r#"{"block_time":"2026-12-16T00:00:01.5","block_number":123457,"events":[]}
"#,
        )
        .unwrap();
    }
    let dir = NodeDir::new(root, &cks);
    let markets = [Market::perp("BTC", 5), Market::perp("SOL", 2)];
    let w = Window {
        from_block: Some(123_457),
        to_block: Some(123_457),
    };
    assert_eq!(dir.segments(w).unwrap(), [w]);
    let files = NodeFiles {
        checkpoints: vec![seed.clone(), end.clone()],
        ..dir.files(w).unwrap()
    };
    let verify = |source: &dyn Source| {
        let loaded = source.load_many(&markets, w).unwrap();
        assert_eq!(loaded.len(), markets.len());
        for l in loaded {
            l.verify(ReplayConfig::default()).unwrap();
        }
    };
    verify(&files);
    verify(&dir);
    let rejects = |window, expected: &str| {
        let message = dir.load_many(&markets, window).unwrap_err().to_string();
        assert!(message.contains(expected), "{message}");
    };
    // Opening either bound selects a BTC-only snapshot, so SOL is required there too.
    for wider in [
        Window {
            from_block: None,
            ..w
        },
        Window {
            to_block: None,
            ..w
        },
    ] {
        rejects(wider, "SOL");
    }
    // Height comes from these info snapshots alone, in arbitrary order.
    let paths = ["end.gz", "future.gz", "old.gz", "seed.gz"].map(|p| root.join(p));
    for (src, dst) in [&end, &future, &old, &seed].iter().zip(&paths) {
        fs::copy(src, dst).unwrap();
    }
    verify(&NodeFiles {
        checkpoints: paths.to_vec(),
        ..files
    });
    // Every copy at a selected height must have both books.
    let duplicate = cks.join("copy_123456.json.gz");
    snapshot(&duplicate, 123_456, BTC);
    rejects(w, "SOL");
    snapshot(
        &duplicate,
        123_456,
        r#"[["BTC",[[],[]]],["SOL",[[{"side":"B","limitPx":"10","sz":"1","oid":1}],[]]]]"#,
    );
    rejects(w, "conflicting checkpoints at height 123456");
    fs::remove_file(duplicate).unwrap();
    snapshot(&end, 123_457, BTC);
    rejects(w, "SOL");
    snapshot(&end, 123_457, BOTH);
    // Even an excluded checkpoint must establish a trustworthy height.
    snapshot(&old, 123_456, BOTH);
    rejects(w, "123455");
}
