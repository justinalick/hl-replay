//! Book rebuilding: the book at a checkpoint's block equals the node's own
//! checkpoint, and an exported L4 file reads back as the same book.

use hyperghost::node::{NodeReader, open, read_checkpoint, read_checkpoint_file, verified_replay};
use hyperghost::replay::ReplayConfig;
use hyperghost::snapshot::{At, book_at, l2, write_l2_csv, write_l4};
use hyperghost::{Scale, Side};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const SEED: u64 = 1_260_150_000;
const END: u64 = 1_260_160_000;

fn scale() -> Scale {
    Scale::perp(2)
}

fn checkpoint(h: u64) -> hyperghost::node::Checkpoint {
    read_checkpoint_file(
        format!("{DIR}/sol_{h}_l4_checkpoint.json.gz"),
        "SOL",
        scale(),
        Some(h),
    )
    .unwrap()
}

#[test]
fn rebuilt_books_match_checkpoints_and_export_round_trips() {
    let base = format!("{DIR}/sol_{}_{END}", SEED + 1);
    let d = NodeReader::new("SOL", scale())
        .read(
            open(format!("{base}_node_raw_book_diffs.jsonl.gz")).unwrap(),
            open(format!("{base}_node_fills.jsonl.gz")).unwrap(),
        )
        .unwrap();
    let cks = [checkpoint(SEED), checkpoint(END)];
    let window = || {
        verified_replay(&d, &cks, ReplayConfig::default())
            .unwrap()
            .0
    };

    // At the end checkpoint's block: exactly the node's book.
    let (book, stamp) = book_at(window(), At::Block(END)).unwrap();
    assert_eq!(stamp.unwrap().height, Some(END));
    assert_eq!(book.snapshot(), cks[1].snapshot());

    // Before the first block: the seed.
    let (seed, none) = book_at(window(), At::Block(SEED)).unwrap();
    assert_eq!(none, None);
    assert_eq!(seed.snapshot(), cks[0].snapshot());

    // Mid-window, by height and by that block's time: the same book.
    let (mid, s) = book_at(window(), At::Block(SEED + 5_000)).unwrap();
    let s = s.unwrap();
    assert!(s.height.unwrap() <= SEED + 5_000);
    let (by_time, _) = book_at(window(), At::TimeNs(s.ts_ns)).unwrap();
    assert_eq!(mid.snapshot(), by_time.snapshot());

    // Export as a node checkpoint, read back: the same orders in the same
    // queue order.
    let mut out = Vec::new();
    write_l4(&mut out, &mid, "SOL", scale()).unwrap();
    let back = read_checkpoint(&out[..], "SOL", scale(), s.height).unwrap();
    assert_eq!(back.snapshot(), mid.snapshot());

    // L2: best levels, sizes summed.
    let levels = l2(&mid, 5);
    assert_eq!(levels.iter().filter(|l| l.side == Side::Bid).count(), 5);
    assert_eq!(levels[0].px, mid.best_bid().unwrap());
    let mut csv = Vec::new();
    write_l2_csv(&mut csv, &mid, 5, scale()).unwrap();
    assert_eq!(String::from_utf8(csv).unwrap().lines().count(), 11);
}

#[test]
fn duplicate_market_books_cannot_select_a_seed_by_file_order() {
    let empty = r#"["SOL",[[],[]]]"#;
    let bid = r#"["SOL",[[{"side":"B","limitPx":"10","sz":"1","oid":7}],[]]]"#;
    for books in [format!("[{empty},{bid}]"), format!("[{bid},{empty}]")] {
        for text in [
            books.clone(),
            format!("[42,{books}]"),
            format!(r#"{{"height":42,"books":{books}}}"#),
        ] {
            assert!(read_checkpoint(text.as_bytes(), "SOL", scale(), Some(42)).is_err());
        }
    }
}
