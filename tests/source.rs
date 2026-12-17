//! Every source gives the same verified replay: a node data directory laid
//! out as the node writes it, the same files named one by one, and the
//! Oxford hour.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use hl_replay::replay::ReplayConfig;
use hl_replay::source::{Market, NodeDir, NodeFiles, OxfordFiles, Source, Window};

const NODE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const OX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/oxford");
const SEED: u64 = 1_260_150_000;
const END: u64 = 1_260_160_000;

fn fixture(kind: &str) -> String {
    let mut s = String::new();
    hl_replay::node::open(format!(
        "{NODE}/sol_{}_{END}_node_{kind}.jsonl.gz",
        SEED + 1
    ))
    .unwrap()
    .read_to_string(&mut s)
    .unwrap();
    s
}

/// The fixture as a node writes it: two hourly files per stream (cut at
/// line 4,000), plus a checkpoint directory.
fn node_dir(tag: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("hlr-source-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (kind, stream) in [
        ("raw_book_diffs", "node_raw_book_diffs_by_block"),
        ("fills", "node_fills_by_block"),
    ] {
        let text = fixture(kind);
        let lines: Vec<&str> = text.lines().collect();
        let day = root
            .join("data")
            .join(stream)
            .join("hourly")
            .join("20261216");
        std::fs::create_dir_all(&day).unwrap();
        for (hour, part) in [(19, &lines[..4000]), (20, &lines[4000..])] {
            let mut f = std::fs::File::create(day.join(hour.to_string())).unwrap();
            writeln!(f, "{}", part.join("\n")).unwrap();
        }
    }
    let cks = root.join("checkpoints");
    std::fs::create_dir_all(&cks).unwrap();
    for h in [SEED, END] {
        let name = format!("sol_{h}_l4_checkpoint.json.gz");
        std::fs::copy(Path::new(NODE).join(&name), cks.join(&name)).unwrap();
    }
    (root.join("data"), cks)
}

#[test]
fn a_node_directory_replays_like_the_files() {
    let (data, cks) = node_dir("files");
    let sol = Market::perp("SOL", 2);
    let dir = NodeDir::new(&data, &cks);
    let loaded = dir.load(&sol, Window::default()).unwrap();
    assert_eq!(loaded.events().len(), 264_238);
    let w = loaded.verify(ReplayConfig::default()).unwrap();
    assert_eq!(w.report().events, 264_238);

    let files = NodeFiles {
        diffs: vec![format!("{NODE}/sol_{}_{END}_node_raw_book_diffs.jsonl.gz", SEED + 1).into()],
        fills: vec![format!("{NODE}/sol_{}_{END}_node_fills.jsonl.gz", SEED + 1).into()],
        checkpoints: [SEED, END]
            .iter()
            .map(|h| format!("{NODE}/sol_{h}_l4_checkpoint.json.gz").into())
            .collect(),
        ..NodeFiles::default()
    };
    let same = files.load(&sol, Window::default()).unwrap();
    assert_eq!(same.events(), loaded.events());

    // A window that ends before the second checkpoint checks nothing, so
    // it is refused rather than called verified.
    let short = Window {
        to_block: Some(SEED + 5_000),
        ..Window::default()
    };
    let part = dir.load(&sol, short).unwrap();
    assert_eq!(
        part.verify(ReplayConfig::default()).unwrap_err().check,
        "checkpoint"
    );

    // A window that starts after the last checkpoint has no seed.
    let late = Window {
        from_block: Some(SEED),
        ..Window::default()
    };
    assert!(dir.load(&sol, late).is_err());
    let _ = std::fs::remove_dir_all(data.parent().unwrap());
}

/// A flat directory (the bundled fixture, or a vendor's copy) is read the
/// way `hl-replay check` reads it, with checkpoints in the same directory.
#[test]
fn a_flat_directory_is_a_node_directory_too() {
    let sol = Market::perp("SOL", 2);
    let loaded = NodeDir::new(NODE, NODE)
        .load(&sol, Window::default())
        .unwrap();
    assert_eq!(loaded.events().len(), 264_238);
    assert!(loaded.verify(ReplayConfig::default()).is_ok());
}

#[test]
fn the_oxford_hour_is_a_source_too() {
    let ox = OxfordFiles {
        diffs: format!("{OX}/btc_20251201_00_book_diffs.jsonl.gz").into(),
        statuses: format!("{OX}/btc_20251201_00_order_statuses.bin.gz").into(),
        trades: format!("{OX}/btc_20251201_00_trades.jsonl.gz").into(),
    };
    let btc = Market::perp("BTC", 5);
    let loaded = ox.load(&btc, Window::default()).unwrap();
    let w = loaded.verify(ReplayConfig::default()).unwrap();
    assert_eq!(w.report().events, 173_367);
}

#[test]
fn a_long_range_loads_one_checkpoint_interval_at_a_time() {
    use hl_replay::snapshot::{At, book_at, write_l4};
    let (data, cks) = node_dir("segments");
    let sol = Market::perp("SOL", 2);
    let dir = NodeDir::new(&data, &cks);
    // A middle checkpoint, written from the verified rebuild, splits the
    // range in two; the second half is still checked against the node's.
    let mid = SEED + 5_000;
    let whole = dir.load(&sol, Window::default()).unwrap();
    let (book, _) = book_at(
        whole.verify(ReplayConfig::default()).unwrap(),
        At::Block(mid),
    )
    .unwrap();
    let mut f = std::fs::File::create(cks.join(format!("sol_{mid}_l4.json"))).unwrap();
    write_l4(&mut f, &book, "SOL", sol.scale).unwrap();
    drop(f);

    let segs = dir.segments(Window::default()).unwrap();
    assert_eq!(
        segs.iter()
            .map(|w| (w.from_block, w.to_block))
            .collect::<Vec<_>>(),
        [(Some(SEED + 1), Some(mid)), (Some(mid + 1), Some(END))]
    );
    let mut events = 0;
    for w in segs {
        let part = dir.load(&sol, w).unwrap();
        let v = part.verify(ReplayConfig::default()).unwrap();
        assert!(v.report().events > 0);
        events += part.events().len();
    }
    assert_eq!(events, 264_238);
    let tail = dir
        .segments(Window {
            from_block: Some(mid + 1),
            ..Window::default()
        })
        .unwrap();
    assert_eq!(tail.len(), 1);
    let _ = std::fs::remove_dir_all(data.parent().unwrap());
}

/// A checkpoint whose name carries no height is an error that names it,
/// not a file skipped without a word (issue 66).
#[test]
fn a_checkpoint_with_no_height_in_its_name_is_an_error() {
    let ck = std::env::temp_dir().join(format!("hlr-src-noheight-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&ck);
    std::fs::create_dir_all(&ck).unwrap();
    for (from, to) in [
        (
            format!("sol_{SEED}_l4_checkpoint.json.gz"),
            format!("{SEED}.json.gz"),
        ),
        (
            format!("sol_{END}_l4_checkpoint.json.gz"),
            "latest.json.gz".to_owned(),
        ),
    ] {
        std::fs::copy(Path::new(NODE).join(from), ck.join(to)).unwrap();
    }
    std::fs::write(ck.join("notes.md"), "not a checkpoint").unwrap();
    let err = NodeDir::new(NODE, &ck)
        .load(&Market::perp("SOL", 2), Window::default())
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("latest.json.gz") && err.contains("no block height"),
        "{err}"
    );
    std::fs::rename(ck.join("latest.json.gz"), ck.join(format!("{END}.json.gz"))).unwrap();
    let loaded = NodeDir::new(NODE, &ck)
        .load(&Market::perp("SOL", 2), Window::default())
        .unwrap();
    assert!(loaded.verify(ReplayConfig::default()).is_ok());
    let _ = std::fs::remove_dir_all(&ck);
}
