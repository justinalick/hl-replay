//! Every source gives the same verified replay: a node data directory laid
//! out as the node writes it, the same files named one by one, and the
//! Oxford hour.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[path = "data/zst/frames.rs"]
mod frames;

use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Market, NodeDir, NodeFiles, OxfordFiles, Source, Window};

const NODE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const OX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/oxford");
const SEED: u64 = 1_260_150_000;
const END: u64 = 1_260_160_000;

fn fixture(kind: &str) -> String {
    let mut s = String::new();
    hyperghost::node::open(format!(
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
    let root = std::env::temp_dir().join(format!("hyperghost-source-{tag}-{}", std::process::id()));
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
/// way `hyperghost check` reads it, with checkpoints in the same directory.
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
    use hyperghost::snapshot::{At, book_at, write_l4};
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
    let ck = std::env::temp_dir().join(format!("hyperghost-src-noheight-{}", std::process::id()));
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

/// An hour's first height bounds neither that hour nor its predecessor.
fn check_boundary_copy(earlier: bool) {
    let tag = if earlier { "earlier" } else { "later" };
    let root = std::env::temp_dir().join(format!("hyperghost-source-{tag}-{}", std::process::id()));
    let cks = root.join("checkpoints");
    let diffs = root.join("node_raw_book_diffs_by_block/hourly/20261216");
    let fills = root.join("node_fills_by_block/hourly/20261216");
    for path in [&cks, &diffs, &fills] {
        std::fs::create_dir_all(path).unwrap();
    }
    let checkpoints = [100, 102].map(|h| cks.join(format!("{h:06}.json")));
    for p in &checkpoints {
        std::fs::write(p, r#"[["SOL",[[],[]]]]"#).unwrap();
    }
    let line = |b, t| {
        format!(
            r#"{{"local_time":"x","block_time":"2026-12-16T00:00:{t:02}.5","block_number":{b},"events":[]}}"#
        ) + "\n"
    };
    let main = line(101, 1) + &line(102, 2);
    std::fs::write(diffs.join("9"), &main).unwrap();
    std::fs::write(fills.join("9"), &main).unwrap();
    let repeat = fills.join(if earlier { "8.zst" } else { "10.zst" });
    let hours = if earlier {
        vec![repeat.clone(), fills.join("9")]
    } else {
        vec![fills.join("9"), repeat.clone()]
    };
    let explicit = NodeFiles {
        diffs: vec![diffs.join("9")],
        fills: hours,
        checkpoints: checkpoints.to_vec(),
        ..NodeFiles::default()
    };
    let dir = NodeDir::new(&root, &cks);
    let sol = Market::perp("SOL", 2);
    let window = Window {
        from_block: Some(101),
        to_block: Some(102),
    };

    for conflicting in [false, true] {
        let head = if earlier { line(100, 0) } else { line(103, 3) };
        let text = head + &line(101, if conflicting { 4 } else { 1 });
        // A single-segment zstd frame with one raw block. No external encoder.
        let len = u8::try_from(text.len()).unwrap();
        let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0x20, len];
        frame.extend_from_slice(&(u32::from(len) * 8 + 1).to_le_bytes()[..3]);
        frame.extend_from_slice(text.as_bytes());
        std::fs::write(&repeat, frame).unwrap();

        for result in [explicit.load(&sol, window), dir.load(&sol, window)] {
            if conflicting {
                let err = result.unwrap_err().to_string();
                assert!(err.contains("block 101 has two different copies"), "{err}");
            } else {
                let loaded = result.unwrap();
                loaded.verify(ReplayConfig::default()).unwrap();
            }
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn earlier_hour_can_hold_a_copy_of_the_first_requested_block() {
    check_boundary_copy(true);
}

#[test]
fn later_hour_can_rewind_after_the_last_requested_block() {
    check_boundary_copy(false);
}

#[test]
fn mixed_hourly_layouts_cannot_hide_a_stream() {
    let root = std::env::temp_dir().join(format!("hyperghost-mixed-hours-{}", std::process::id()));
    let day = |name: &str| root.join(name).join("hourly/20261216");
    for name in [
        "node_fills_by_block",
        "node_raw_book_diffs_by_block",
        "node_fills",
    ] {
        std::fs::create_dir_all(day(name)).unwrap();
        std::fs::write(day(name).join("1"), "{\"block_number\":101}\n").unwrap();
    }
    let dir = NodeDir::new(&root, &root);
    let result = dir.files(Window::default());
    std::fs::remove_dir_all(root).unwrap();
    let message = result.unwrap_err().to_string();
    assert!(
        message.contains("node_fills_by_block") && message.contains("node_fills/hourly"),
        "{message}"
    );
}

#[test]
fn loose_files_must_not_be_silently_ignored_beside_hourly_streams() {
    let root = std::env::temp_dir().join(format!("hyperghost-loose-hours-{}", std::process::id()));
    for name in ["node_fills_by_block", "node_raw_book_diffs_by_block"] {
        let day = root.join(name).join("hourly/20261216");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(day.join("9"), "{\"block_number\":101}\n").unwrap();
    }
    let extra = root.join("backfill");
    std::fs::create_dir_all(&extra).unwrap();
    std::fs::write(extra.join("node_fills.jsonl"), "{\"block_number\":101}\n").unwrap();
    let result = NodeDir::new(&root, &root).files(Window::default());
    std::fs::remove_dir_all(root).unwrap();
    assert!(result.unwrap_err().to_string().contains("node_fills.jsonl"));
}

#[test]
fn hourly_sidecars_and_parent_names_are_not_streams() {
    let root = std::env::temp_dir().join(format!("node_fills_backup-{}", std::process::id()));
    for name in ["node_fills_by_block", "node_raw_book_diffs_by_block"] {
        let day = root.join(name).join("hourly/20261216");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(day.join("9"), "").unwrap();
        std::fs::write(day.join("checksums.txt"), "metadata").unwrap();
    }
    std::fs::write(root.join("README"), "notes").unwrap();
    std::fs::write(root.join("l4_checkpoint_100000.json"), "").unwrap();
    let discovered = hyperghost::check::find(&root, None).unwrap();
    let day = root.join("node_raw_book_diffs_by_block/hourly/20261216");
    assert_eq!(hyperghost::check::find(day, None).unwrap().diffs.len(), 1);
    let files = NodeDir::new(&root, &root).files(Window::default());
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!((discovered.diffs.len(), discovered.fills.len()), (1, 1));
    let files = files.unwrap();
    assert_eq!(files.checkpoints.len(), 1);
}

#[cfg(unix)]
#[test]
fn hourly_directory_link_is_checked_without_following_unrelated_loops() {
    use std::os::unix::fs::symlink;
    let root = std::env::temp_dir().join(format!("hyperghost-linked-day-{}", std::process::id()));
    let data = root.join("data");
    let hours = data.join("node_order_statuses_by_block/hourly");
    let elsewhere = root.join("elsewhere");
    std::fs::create_dir_all(&hours).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("9.gz"), "invalid gzip").unwrap();
    symlink(&elsewhere, hours.join("20261216")).unwrap();
    symlink(&data, data.join("loop")).unwrap();
    let report = hyperghost::check::check(&data).unwrap();
    let stream = hyperghost::check::find(hours.parent().unwrap(), None).unwrap();
    let hourly = hyperghost::check::find(&hours, None).unwrap();
    symlink(elsewhere.join("missing"), elsewhere.join("10.gz")).unwrap();
    let broken = hyperghost::check::check(&data).unwrap();
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(stream.statuses.len(), 1);
    assert_eq!(hourly.statuses, stream.statuses);
    assert_eq!(broken.streams[0].files.len(), 2);
    assert!(broken.streams[0].files[1].error.is_some());
    assert_eq!(report.streams.len(), 1);
    assert!(report.streams[0].files[0].error.is_some());
}

#[cfg(unix)]
#[test]
fn hourly_directory_link_damage_is_not_a_missing_optional_stream() {
    use std::os::unix::fs::symlink;
    let root = std::env::temp_dir().join(format!("hyperghost-dangling-day-{}", std::process::id()));
    for stream in ["node_fills", "node_raw_book_diffs"] {
        let day = root.join(stream).join("hourly/20261216");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(day.join("9"), "").unwrap();
    }
    std::fs::write(root.join("l4_checkpoint_100000.json"), "").unwrap();
    let data = NodeDir::new(&root, &root);
    data.files(Window::default()).unwrap();
    let stream = root.join("node_order_statuses_by_block");
    std::fs::create_dir_all(&stream).unwrap();
    let mut results = vec![];
    for link in [stream.join("hourly"), stream.join("hourly/20261216")] {
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(root.join("missing"), &link).unwrap();
        results.push((
            hyperghost::check::find(&root, None),
            data.files(Window::default()),
        ));
        std::fs::remove_file(link).unwrap();
    }
    std::fs::remove_dir_all(root).unwrap();
    for (found, files) in results {
        assert!(found.is_err(), "{found:?}");
        assert!(files.is_err(), "{files:?}");
    }
}

/// Empty-book checkpoints at `heights`, and block lines with no events.
fn small_files(root: &Path, heights: &[u64]) -> Vec<PathBuf> {
    std::fs::create_dir_all(root).unwrap();
    heights
        .iter()
        .map(|h| {
            let p = root.join(format!("{h:06}.json"));
            std::fs::write(&p, r#"[["SOL",[[],[]]]]"#).unwrap();
            p
        })
        .collect()
}

fn empty_line(b: u64) -> String {
    format!(
        r#"{{"local_time":"x","block_time":"2026-12-16T00:00:{:02}.5","block_number":{b},"events":[]}}"#,
        b % 60
    )
}

/// Audit finding N9 (2026-12-21): with no end given, a checkpoint beyond
/// the end of the files (written before its hour was flushed) used to fail
/// the whole load. It is now left out and named; an asked end past the
/// data is still an error, and so is a damaged file.
#[test]
fn a_default_window_ignores_checkpoints_beyond_the_data() {
    let root =
        std::env::temp_dir().join(format!("hyperghost-source-beyond-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let cks = small_files(&root, &[100, 102, 105, 107]);
    let lines: Vec<String> = (101..=103).map(empty_line).collect();
    let text = lines.join("\n") + "\n";
    let diffs = root.join("diffs");
    let fills = root.join("fills");
    let statuses = root.join("statuses");
    std::fs::write(&diffs, &text).unwrap();
    std::fs::write(&fills, &text).unwrap();
    // Statuses end one block earlier: the window ends where every stream
    // reaches.
    std::fs::write(&statuses, lines[..2].join("\n") + "\n").unwrap();
    let sol = Market::perp("SOL", 2);
    let named = NodeFiles {
        diffs: vec![diffs.clone()],
        fills: vec![fills.clone()],
        checkpoints: cks.clone(),
        ..NodeFiles::default()
    };
    let loaded = named.load(&sol, Window::default()).unwrap();
    let hyperghost::source::Loaded::Node { data, checkpoints } = &loaded else {
        panic!("node data");
    };
    assert_eq!(
        checkpoints.iter().map(|c| c.height).collect::<Vec<_>>(),
        [100, 102]
    );
    assert_eq!(data.report.checkpoints_beyond_data, [105, 107]);
    assert_eq!(data.blocks, Some((101, 102)));
    loaded.verify(ReplayConfig::default()).unwrap();

    let with_statuses = NodeFiles {
        statuses: vec![statuses],
        ..named.clone()
    };
    let loaded = with_statuses.load(&sol, Window::default()).unwrap();
    let hyperghost::source::Loaded::Node { data, .. } = &loaded else {
        panic!("node data");
    };
    assert_eq!(data.report.checkpoints_beyond_data, [105, 107]);

    // An asked end past the data is an error.
    let to = |t| Window {
        from_block: None,
        to_block: Some(t),
    };
    assert!(named.load(&sol, to(105)).is_err());
    let plain = named.load(&sol, to(102)).unwrap();
    let hyperghost::source::Loaded::Node { data, .. } = &plain else {
        panic!("node data");
    };
    assert_eq!(data.report.checkpoints_beyond_data, Vec::<u64>::new());

    // No checkpoint after the seed within the data: still an error.
    let early = NodeFiles {
        checkpoints: vec![cks[0].clone(), cks[2].clone()],
        ..named.clone()
    };
    assert!(early.load(&sol, Window::default()).is_err());

    // A damaged last file is never taken for the end of the data.
    for check in [frames::Check::Good, frames::Check::Bad] {
        let zst = root.join("diffs.zst");
        std::fs::write(&zst, frames::frames_of_lines(&lines, &[2], check)).unwrap();
        let z = NodeFiles {
            diffs: vec![zst],
            ..named.clone()
        };
        let r = z.load(&sol, Window::default());
        if check == frames::Check::Good {
            r.unwrap().verify(ReplayConfig::default()).unwrap();
        } else {
            let e = r.unwrap_err().to_string();
            assert!(e.contains("checksum"), "{e}");
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// Audit finding N2: a conflicting copy of a block in the second frame of
/// a `.zst` hour fails a directory load, as it would in one frame.
#[test]
fn a_conflict_in_a_later_zst_frame_fails_the_load() {
    let root =
        std::env::temp_dir().join(format!("hyperghost-source-frames-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let cks = root.join("cks");
    small_files(&cks, &[100, 103]);
    let day = |s: &str| root.join(format!("data/node_{s}_by_block/hourly/20261216"));
    let lines: Vec<String> = (101..=103).map(empty_line).collect();
    std::fs::create_dir_all(day("fills")).unwrap();
    std::fs::write(day("fills").join("9"), lines.join("\n") + "\n").unwrap();
    std::fs::create_dir_all(day("raw_book_diffs")).unwrap();
    let dir = NodeDir::new(root.join("data"), &cks);
    let sol = Market::perp("SOL", 2);
    for conflicting in [false, true] {
        let mut copy = empty_line(102);
        if conflicting {
            copy = copy.replace(".5", ".6");
        }
        let all = [lines.clone(), vec![copy]].concat();
        std::fs::write(
            day("raw_book_diffs").join("9.zst"),
            frames::frames_of_lines(&all, &[3], frames::Check::Good),
        )
        .unwrap();
        let r = dir.load(&sol, Window::default());
        if conflicting {
            let e = r.unwrap_err().to_string();
            assert!(e.contains("two different copies"), "{e}");
        } else {
            r.unwrap().verify(ReplayConfig::default()).unwrap();
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// A narrow window reads the hours that can hold it plus one neighbour on
/// each side, not the whole retention. Hours further away are not opened
/// past their first line: listing every file in `NodeFiles` still checks
/// them all.
#[test]
fn a_narrow_window_reads_only_nearby_hours() {
    let root = std::env::temp_dir().join(format!("hyperghost-source-near-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let cks = root.join("checkpoints");
    let diffs = root.join("node_raw_book_diffs_by_block/hourly/20261216");
    let fills = root.join("node_fills_by_block/hourly/20261216");
    for path in [&cks, &diffs, &fills] {
        std::fs::create_dir_all(path).unwrap();
    }
    let checkpoints = [100, 102].map(|h| cks.join(format!("{h:06}.json")));
    for p in &checkpoints {
        std::fs::write(p, r#"[["SOL",[[],[]]]]"#).unwrap();
    }
    let line = |b: u64, t: u64| {
        format!(
            r#"{{"local_time":"x","block_time":"2026-12-16T00:00:{t:02}.5","block_number":{b},"events":[]}}"#
        ) + "\n"
    };
    let hours: [(u32, String); 7] = [
        (6, line(95, 0) + &line(96, 0)),
        (7, line(97, 0) + &line(98, 0)),
        (8, line(99, 0) + &line(100, 0)),
        (9, line(101, 1) + &line(102, 2)),
        (10, line(103, 3)),
        // A late restart rewriting block 101 differently, two hours on.
        (11, line(104, 4) + &line(101, 9)),
        (12, line(105, 5) + "not json\n" + &line(106, 6)),
    ];
    for (h, text) in &hours {
        std::fs::write(diffs.join(h.to_string()), text).unwrap();
        std::fs::write(fills.join(h.to_string()), text).unwrap();
    }
    let window = Window {
        from_block: Some(101),
        to_block: Some(102),
    };
    let picked = NodeDir::new(&root, &cks).files(window).unwrap();
    let names = |v: &[PathBuf]| -> Vec<String> {
        v.iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    };
    assert_eq!(names(&picked.diffs), ["8", "9", "10"]);
    assert_eq!(names(&picked.fills), ["8", "9", "10"]);
    let sol = Market::perp("SOL", 2);
    NodeDir::new(&root, &cks)
        .load(&sol, window)
        .unwrap()
        .verify(ReplayConfig::default())
        .unwrap();

    // Every hour, listed explicitly: the far rewrite is caught.
    let all = |dir: &Path| hours.iter().map(|(h, _)| dir.join(h.to_string())).collect();
    let explicit = NodeFiles {
        diffs: all(&diffs),
        fills: all(&fills),
        checkpoints: checkpoints.to_vec(),
        ..NodeFiles::default()
    };
    let err = explicit.load(&sol, window).unwrap_err().to_string();
    assert!(err.contains("block 101 has two different copies"), "{err}");
    std::fs::remove_dir_all(root).unwrap();
}

/// Review finding R1 (2026-12-21): with no end given, a block missing in
/// the middle (103, with 104 and 105 after it) was taken for the end of
/// the data, and the load ended quietly at checkpoint 102. Only files that
/// hold nothing after the missing block may shorten the window; a gap is
/// an error, as `check` says.
#[test]
fn a_gap_in_the_middle_is_not_the_end_of_the_data() {
    let root =
        std::env::temp_dir().join(format!("hyperghost-source-mid-gap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let sol = Market::perp("SOL", 2);
    for (checkpoints, blocks, gap) in [
        (vec![100, 102, 107], vec![101, 102, 104, 105], 103),
        (
            vec![1_000_000, 1_000_002, 1_000_005, 1_000_007],
            vec![
                1_000_001, 1_000_002, 1_000_003, 1_000_005, 1_000_006, 1_000_007,
            ],
            1_000_004,
        ),
    ] {
        let _ = std::fs::remove_dir_all(&root);
        let cks = small_files(&root.join("cks"), &checkpoints);
        let text = blocks
            .iter()
            .map(|&b| empty_line(b) + "\n")
            .collect::<String>();
        // Named files.
        let (diffs, fills) = (root.join("diffs"), root.join("fills"));
        std::fs::write(&diffs, &text).unwrap();
        std::fs::write(&fills, &text).unwrap();
        let named = NodeFiles {
            diffs: vec![diffs],
            fills: vec![fills],
            checkpoints: cks,
            ..NodeFiles::default()
        };
        let e = named.load(&sol, Window::default()).unwrap_err().to_string();
        assert!(e.contains(&format!("block {gap} is missing")), "{e}");
        // The node's hourly layout.
        let day = |s: &str| root.join(format!("data/node_{s}_by_block/hourly/20261216"));
        for s in ["raw_book_diffs", "fills"] {
            std::fs::create_dir_all(day(s)).unwrap();
            std::fs::write(day(s).join("9"), &text).unwrap();
        }
        let dir = NodeDir::new(root.join("data"), root.join("cks"));
        let e = dir.load(&sol, Window::default()).unwrap_err().to_string();
        assert!(e.contains(&format!("block {gap} is missing")), "{e}");
        // With the gap filled, the data ends cleanly before the last
        // checkpoint: the hourly load still stops early (N9).
        let mut all = blocks.clone();
        all.push(gap);
        all.sort_unstable();
        let text = all
            .iter()
            .map(|&b| empty_line(b) + "\n")
            .collect::<String>();
        for s in ["raw_book_diffs", "fills"] {
            std::fs::write(day(s).join("9"), &text).unwrap();
        }
        let loaded = dir.load(&sol, Window::default()).unwrap();
        let hyperghost::source::Loaded::Node { data, .. } = &loaded else {
            panic!("node data");
        };
        let last_block = all[all.len() - 1];
        let beyond: Vec<u64> = checkpoints
            .iter()
            .copied()
            .filter(|&h| h > last_block)
            .collect();
        assert_eq!(data.report.checkpoints_beyond_data, beyond);
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// Review finding R2 (2026-12-21): a window shortened because one stream
/// ends early still checks every stream to the end of its files, as the
/// full window would have. Blocks 101..=105 everywhere and checkpoints 100,
/// 102, 107: a conflicting copy of 104 at the end of the diffs, or 104
/// missing from them, used to load as a window ending at 102.
#[test]
fn a_shortened_window_still_checks_the_rest_of_the_files() {
    let root = std::env::temp_dir().join(format!(
        "hyperghost-source-short-tail-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let cks = small_files(&root, &[100, 102, 107]);
    let sol = Market::perp("SOL", 2);
    let text = |bs: &[u64]| bs.iter().map(|&b| empty_line(b) + "\n").collect::<String>();
    let (diffs, fills) = (root.join("diffs"), root.join("fills"));
    std::fs::write(&fills, text(&[101, 102, 103, 104, 105])).unwrap();
    let node = NodeFiles {
        diffs: vec![diffs.clone()],
        fills: vec![fills],
        checkpoints: cks,
        ..NodeFiles::default()
    };
    let conflict = text(&[101, 102, 103, 104, 105, 106]) + &empty_line(104).replace(".5", ".6");
    for (body, error) in [
        (text(&[101, 102, 103, 104, 105, 106]), None),
        (conflict + "\n", Some("block 104 has two different copies")),
        (
            text(&[101, 102, 103, 105, 106]),
            Some("block 104 is missing"),
        ),
    ] {
        std::fs::write(&diffs, body).unwrap();
        let r = node.load(&sol, Window::default());
        match error {
            None => {
                let loaded = r.unwrap();
                let hyperghost::source::Loaded::Node { data, .. } = &loaded else {
                    panic!("node data");
                };
                assert_eq!(data.report.checkpoints_beyond_data, [107]);
                assert_eq!(data.blocks, Some((101, 102)));
            }
            Some(want) => {
                let e = r.unwrap_err().to_string();
                assert!(e.contains(want), "{e}");
            }
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// A copy of a fixture directory (as symlinks) with one more checkpoint,
/// 10,000 blocks past the data: a copy of the last one under a later
/// height, as a node leaves one written before its hour was flushed.
#[cfg(unix)]
fn fixture_with_checkpoint_beyond(fixture: &str, tag: &str, last: &str, beyond: &str) -> PathBuf {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(fixture);
    let dir = std::env::temp_dir().join(format!("hyperghost-source-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for e in std::fs::read_dir(&src).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "gz") {
            std::os::unix::fs::symlink(&p, dir.join(p.file_name().unwrap())).unwrap();
        }
    }
    std::fs::copy(src.join(last), dir.join(beyond)).unwrap();
    dir
}

/// Review finding R2b (2026-12-21): a load that leaves out checkpoints
/// beyond the data (N9) says so: `forecast` and `holdout` name them on
/// stderr and still report on the window the data reaches.
#[cfg(unix)]
#[test]
fn forecast_and_holdout_warn_of_checkpoints_beyond_the_data() {
    let bin = env!("CARGO_BIN_EXE_hyperghost");
    for (cmd, fixture, coin, decimals, last, beyond) in [
        (
            "forecast",
            "node",
            "SOL",
            "2",
            1_260_160_000_u64,
            1_260_170_000_u64,
        ),
        (
            "holdout",
            "node_hip3",
            "xyz:GOLD",
            "4",
            1_260_590_000,
            1_260_600_000,
        ),
    ] {
        let prefix = if cmd == "forecast" { "sol" } else { "xyzGOLD" };
        let dir = fixture_with_checkpoint_beyond(
            fixture,
            cmd,
            &format!("{prefix}_{last}_l4_checkpoint.json.gz"),
            &format!("{prefix}_{beyond}_l4_checkpoint.json.gz"),
        );
        let o = std::process::Command::new(bin)
            .args([cmd, dir.to_str().unwrap(), coin, decimals])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "{cmd}: {stderr}");
        assert!(
            stderr.contains(&format!(
                "warning: the data ends before checkpoint(s) [{beyond}]; the window stops at block {last}"
            )),
            "{cmd}: {stderr}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// Review finding (2026-12-23): just after an hour rolls over, the node may
/// have written only part of the new hour's first line. Choosing hours read
/// that line's block number, so every directory load failed, even of an
/// old window. A plain file's cut-off first line now counts as no block.
#[test]
fn a_cut_off_first_line_in_the_newest_hour_does_not_fail_older_windows() {
    let root =
        std::env::temp_dir().join(format!("hyperghost-source-cutfirst-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let cks = root.join("checkpoints");
    let diffs = root.join("node_raw_book_diffs_by_block/hourly/20261216");
    let fills = root.join("node_fills_by_block/hourly/20261216");
    for path in [&cks, &diffs, &fills] {
        std::fs::create_dir_all(path).unwrap();
    }
    for h in [100, 102] {
        std::fs::write(cks.join(format!("{h:06}.json")), r#"[["SOL",[[],[]]]]"#).unwrap();
    }
    let lines = |bs: &[u64]| bs.iter().map(|&b| empty_line(b) + "\n").collect::<String>();
    for dir in [&diffs, &fills] {
        std::fs::write(dir.join("8"), lines(&[99, 100])).unwrap();
        std::fs::write(dir.join("9"), lines(&[101, 102, 103])).unwrap();
        // The new hour: half of its first line.
        std::fs::write(dir.join("10"), r#"{"local_time":"x","block_ti"#).unwrap();
    }
    let window = Window {
        from_block: Some(101),
        to_block: Some(102),
    };
    let sol = Market::perp("SOL", 2);
    NodeDir::new(&root, &cks)
        .load(&sol, window)
        .unwrap()
        .verify(ReplayConfig::default())
        .unwrap();
    // A compressed hour cannot be growing: a bad first line stays an error.
    for dir in [&diffs, &fills] {
        std::fs::remove_file(dir.join("10")).unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, br#"{"local_time":"x","block_ti"#).unwrap();
        std::fs::write(dir.join("10.gz"), gz.finish().unwrap()).unwrap();
    }
    assert!(NodeDir::new(&root, &cks).load(&sol, window).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn conflicting_seed_copies_cannot_be_hidden_by_a_window_start() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let cks = small_files(root, &[100, 102]);
    let other = root.join("copy_000100.json");
    let tape = root.join("empty.jsonl");
    std::fs::write(&tape, format!("{}\n{}\n", empty_line(101), empty_line(102))).unwrap();
    let files = NodeFiles {
        diffs: vec![tape.clone()],
        fills: vec![tape],
        checkpoints: vec![other.clone(), cks[0].clone(), cks[1].clone()],
        ..NodeFiles::default()
    };
    let market = Market::perp("SOL", 2);
    let window = Window {
        from_block: Some(101),
        to_block: Some(102),
    };
    std::fs::write(&other, r#"[100,[["SOL",[[],[]]]]]"#).unwrap();
    files
        .load(&market, window)
        .unwrap()
        .verify(ReplayConfig::default())
        .unwrap();

    std::fs::write(
        &other,
        r#"[["SOL",[[["0x01",{"side":"B","limitPx":"10.0","sz":"1.0","oid":1}]],[]]]]"#,
    )
    .unwrap();
    let result = files.load(&market, window);
    assert!(result.is_err_and(|e| {
        e.to_string()
            .contains("conflicting checkpoints at height 100")
    }));
}
