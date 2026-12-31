//! `hyperghost extract` (ROADMAP M28) on the committed node fixture: the
//! archive replays to exactly what the raw files replay to, other coins'
//! events are dropped without touching the kept ones, ranges are cut at
//! checkpoints, and a damaged or unknown archive is refused.

#[path = "data/zst/frames.rs"]
mod frames;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use hyperghost::extract::{self, Archive, Input, Options};
use hyperghost::replay::ReplayConfig;
use hyperghost::snapshot::{self, At};
use hyperghost::source::{Loaded, Market, NodeFiles, Source, Window};

const NODE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const SEED: u64 = 1_260_150_000;
const MID: u64 = 1_260_155_000;
const END: u64 = 1_260_160_000;

fn raw(kind: &str) -> PathBuf {
    PathBuf::from(format!(
        "{NODE}/sol_{}_{END}_node_{kind}.jsonl.gz",
        SEED + 1
    ))
}

fn ck(h: u64) -> PathBuf {
    PathBuf::from(format!("{NODE}/sol_{h}_l4_checkpoint.json.gz"))
}

fn text(p: &Path) -> String {
    let mut s = String::new();
    hyperghost::node::open(p)
        .unwrap()
        .read_to_string(&mut s)
        .unwrap();
    s
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hyperghost-extract-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn sol() -> Market {
    Market::perp("SOL", 2)
}

fn opts(coins: &[&str]) -> Options {
    Options {
        coins: coins.iter().map(|&c| c.to_owned()).collect(),
        sz_decimals: coins.iter().map(|&c| (c.to_owned(), 2)).collect(),
        ..Options::default()
    }
}

/// The fixture's files as given, plus extra checkpoints.
fn fixture_input(extra: &[(u64, PathBuf)]) -> Input {
    let mut checkpoints = vec![(SEED, ck(SEED)), (END, ck(END))];
    checkpoints.extend_from_slice(extra);
    Input {
        diffs: vec![raw("raw_book_diffs")],
        fills: vec![raw("fills")],
        statuses: vec![],
        checkpoints,
    }
}

fn raw_files(cks: Vec<PathBuf>, heights: Vec<u64>) -> NodeFiles {
    NodeFiles {
        diffs: vec![raw("raw_book_diffs")],
        fills: vec![raw("fills")],
        statuses: vec![],
        checkpoints: cks,
        heights: Some(heights),
    }
}

/// Everything a replay depends on, from loaded data.
fn same(a: &Loaded, b: &Loaded) {
    let (
        Loaded::Node {
            data: a,
            checkpoints: ca,
        },
        Loaded::Node {
            data: b,
            checkpoints: cb,
        },
    ) = (a, b)
    else {
        panic!("node data expected");
    };
    assert_eq!(a.events, b.events);
    assert_eq!(a.paid_taker_blocks, b.paid_taker_blocks);
    assert_eq!(a.report, b.report);
    assert_eq!(a.blocks, b.blocks);
    assert_eq!(ca.len(), cb.len());
    for (x, y) in ca.iter().zip(cb) {
        assert_eq!(x.height, y.height);
        assert_eq!(x.snapshot(), y.snapshot());
    }
}

/// A checkpoint at `MID`, made from a verified replay of the fixture.
fn mid_checkpoint(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let loaded = raw_files(vec![ck(SEED), ck(END)], vec![SEED, END])
        .load(&sol(), Window::default())
        .unwrap();
    let (book, _) = snapshot::book_at(
        loaded.verify(ReplayConfig::default()).unwrap(),
        At::Block(MID),
    )
    .unwrap();
    let p = dir.join(format!("sol_{MID}_l4_checkpoint.json"));
    let mut f = std::fs::File::create(&p).unwrap();
    snapshot::write_l4(&mut f, &book, "SOL", sol().scale).unwrap();
    f.flush().unwrap();
    p
}

#[test]
fn archive_replays_like_the_raw_files() {
    let out = tmp("roundtrip");
    let m = extract::extract(&fixture_input(&[]), &opts(&["SOL"]), &out).unwrap();
    assert_eq!((m.from_block, m.to_block), (SEED + 1, END));
    assert_eq!(m.segments.len(), 1);
    assert_eq!(m.totals["diffs"].events_kept, 264_238);
    assert_eq!(m.totals["fills"].events_kept, 1_862);
    assert_eq!(m.checkpoints[1].orders["SOL"], 11_939);

    // Same lines, byte for byte (SOL is the only coin in the fixture).
    for (kind, seg) in [
        ("raw_book_diffs", &m.segments[0].diffs),
        ("fills", &m.segments[0].fills),
    ] {
        assert_eq!(text(&raw(kind)), text(&out.join(&seg.path)), "{kind}");
    }

    // Same events, counts and checkpoints, and both verify.
    let a = Archive::open(&out).unwrap();
    let from_archive = a
        .load(&a.market("SOL").unwrap(), Window::default())
        .unwrap();
    let from_raw = raw_files(vec![ck(SEED), ck(END)], vec![SEED, END])
        .load(&sol(), Window::default())
        .unwrap();
    same(&from_archive, &from_raw);
    from_archive.verify(ReplayConfig::default()).unwrap();
    let v = a.verify(None).unwrap();
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].checkpoints_matched, 1);
    assert_eq!(v[0].events, from_archive.events().len() as u64);

    // `check` reads an archive as it reads a node's files.
    let r = hyperghost::check::check(&out).unwrap();
    assert_eq!(r.problems, 0, "{}", r.to_text());
    assert_eq!(r.windows.len(), 1);
    assert_eq!((r.windows[0].from, r.windows[0].to), (SEED + 1, END));

    // The same input gives the same bytes.
    let again = tmp("roundtrip-again");
    extract::extract(&fixture_input(&[]), &opts(&["SOL"]), &again).unwrap();
    for p in [
        &m.segments[0].diffs.path,
        &m.segments[0].fills.path,
        &m.checkpoints[0].path,
    ] {
        assert_eq!(
            std::fs::read(out.join(p)).unwrap(),
            std::fs::read(again.join(p)).unwrap()
        );
    }
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_dir_all(&again);
}

/// A node's snapshot lists untriggered stop and take-profit orders with
/// the book's. They do not rest: the replay leaves them out, `check` does
/// not count them, and the archive's manifest must not either.
#[test]
fn the_manifest_counts_only_the_orders_that_rest() {
    let dir = tmp("stop-in");
    std::fs::create_dir_all(&dir).unwrap();
    let mut books: serde_json::Value = serde_json::from_str(&text(&ck(END))).unwrap();
    let bids = books[0][1][0].as_array_mut().unwrap();
    let mut stop = bids[0].clone();
    stop["oid"] = 1.into();
    stop["isTrigger"] = true.into();
    stop["tif"] = serde_json::Value::Null;
    bids.push(stop);
    let with_stop = dir.join(format!("sol_{END}_l4_checkpoint.json"));
    std::fs::write(&with_stop, serde_json::to_vec(&books).unwrap()).unwrap();

    let mut input = fixture_input(&[]);
    input.checkpoints[1].1 = with_stop;
    let out = tmp("stop-out");
    let m = extract::extract(&input, &opts(&["SOL"]), &out).unwrap();
    assert_eq!(m.checkpoints[1].orders["SOL"], 11_939);
    // The archive keeps the snapshot as the node wrote it, and `check`
    // counts the same orders in it.
    let r = hyperghost::check::check(&out).unwrap();
    assert_eq!(r.problems, 0, "{}", r.to_text());
    assert_eq!(r.windows[0].closing.map(|c| c.orders), Some(11_939));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&out);
}

/// A snapshot comes as `[[coin, book], ..]`, as `[height, books]` or as
/// `{"height": .., "books": ..}`, and each book as `[bids, asks]` or under
/// `book_orders`. The reader and `check` take them all, and so must
/// `extract`.
#[test]
fn takes_every_checkpoint_layout_the_reader_takes() {
    use serde_json::json;
    let books: serde_json::Value = serde_json::from_str(&text(&ck(END))).unwrap();
    let under: Vec<_> = books
        .as_array()
        .unwrap()
        .iter()
        .map(|b| json!([b[0], {"book_orders": b[1]}]))
        .collect();
    let layouts = [
        ("height-first", json!([END, books])),
        ("height-first-under", json!([END, under])),
        ("object", json!({"height": END, "books": books})),
        ("object-under", json!({"height": END, "books": under})),
        ("bare-under", json!(under)),
    ];
    for (tag, layout) in layouts {
        let dir = tmp(&format!("layout-in-{tag}"));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("sol_{END}_l4_checkpoint.json"));
        std::fs::write(&p, serde_json::to_vec(&layout).unwrap()).unwrap();
        let mut input = fixture_input(&[]);
        input.checkpoints[1].1 = p;
        let out = tmp(&format!("layout-out-{tag}"));
        let m = extract::extract(&input, &opts(&["SOL"]), &out)
            .unwrap_or_else(|e| panic!("{tag}: {e}"));
        assert_eq!(m.checkpoints[1].orders["SOL"], 11_939, "{tag}");
        // The archive's copy is read back and the book compared with it.
        let v = Archive::open(&out).unwrap().verify(None).unwrap();
        assert_eq!(v[0].checkpoints_matched, 1, "{tag}");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&out);
    }
    // A height in the file that is not the height it is given for is refused.
    let dir = tmp("layout-in-wrong-height");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(format!("sol_{END}_l4_checkpoint.json"));
    std::fs::write(&p, serde_json::to_vec(&json!([END - 1, books])).unwrap()).unwrap();
    let mut input = fixture_input(&[]);
    input.checkpoints[1].1 = p;
    let out = tmp("layout-out-wrong-height");
    let e = extract::extract(&input, &opts(&["SOL"]), &out)
        .unwrap_err()
        .to_string();
    assert!(e.contains(&format!("{}", END - 1)), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&out);
}

/// Each SOL event followed by a copy renamed to another coin, in every
/// stream and checkpoint, written as plain files.
fn two_coin_input(dir: &Path) -> Input {
    std::fs::create_dir_all(dir).unwrap();
    let dup = |line: &str| -> String {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        let mut out = String::from(&line[..line.find("\"events\":[").unwrap() + 10]);
        let evs = v["events"].as_array().unwrap();
        for (i, ev) in evs.iter().enumerate() {
            let s = ev.to_string();
            if i > 0 {
                out.push(',');
            }
            // Other coin first, so the kept events are not simply a prefix.
            out.push_str(&s.replace("\"coin\":\"SOL\"", "\"coin\":\"OTHER\""));
            out.push(',');
            out.push_str(&s);
        }
        out.push_str("]}");
        out
    };
    let mut files = Vec::new();
    for kind in ["raw_book_diffs", "fills"] {
        let p = dir.join(format!("two_{kind}.jsonl"));
        let mut f = std::io::BufWriter::new(std::fs::File::create(&p).unwrap());
        for line in text(&raw(kind)).lines() {
            writeln!(f, "{}", dup(line)).unwrap();
        }
        f.flush().unwrap();
        files.push(p);
    }
    let mut cks = Vec::new();
    for h in [SEED, END] {
        let t = text(&ck(h));
        let books: Vec<(String, serde_json::Value)> = serde_json::from_str(&t).unwrap();
        let other = books[0]
            .1
            .to_string()
            .replace("\"coin\":\"SOL\"", "\"coin\":\"OTHER\"");
        let p = dir.join(format!("two_{h}_l4_checkpoint.json"));
        std::fs::write(
            &p,
            format!("[[\"OTHER\",{other}],[\"SOL\",{}]]", books[0].1),
        )
        .unwrap();
        cks.push((h, p));
    }
    Input {
        diffs: vec![files[0].clone()],
        fills: vec![files[1].clone()],
        statuses: vec![],
        checkpoints: cks,
    }
}

#[test]
fn keeps_only_the_coins_asked_for() {
    let dir = tmp("two-in");
    let input = two_coin_input(&dir);

    // SOL out of a two-coin file loads to what the SOL-only fixture loads
    // to (this test's input re-serialized the events, so bytes differ).
    let out = tmp("two-sol");
    let m = extract::extract(&input, &opts(&["SOL"]), &out).unwrap();
    assert_eq!(m.totals["diffs"].events_read, 2 * 264_238);
    assert_eq!(m.totals["diffs"].events_kept, 264_238);
    let a = Archive::open(&out).unwrap();
    let from_archive = a.load(&sol(), Window::default()).unwrap();
    let from_raw = raw_files(vec![ck(SEED), ck(END)], vec![SEED, END])
        .load(&sol(), Window::default())
        .unwrap();
    same(&from_archive, &from_raw);
    let ck_text = text(&out.join(&m.checkpoints[0].path));
    assert!(!ck_text.contains("OTHER"));

    // Both coins in one pass; each verifies on its own book.
    let both = tmp("two-both");
    extract::extract(&input, &opts(&["SOL", "OTHER"]), &both).unwrap();
    let a = Archive::open(&both).unwrap();
    let v = a.verify(None).unwrap();
    assert_eq!(v.len(), 2);
    assert_eq!(v[0].events, v[1].events);
    assert!(v.iter().all(|v| v.checkpoints_matched == 1));

    // A coin missing from a checkpoint is refused.
    let none = tmp("two-none");
    let e = extract::extract(&input, &opts(&["ETH"]), &none).unwrap_err();
    assert!(e.to_string().contains("no ETH book"), "{e}");
    for d in [&dir, &out, &both, &none] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn cuts_ranges_at_checkpoints() {
    let dir = tmp("mid");
    let mid = mid_checkpoint(&dir);
    let input = fixture_input(&[(MID, mid.clone())]);

    // All of it: two intervals, each verified against its own checkpoint.
    let out = tmp("mid-all");
    let m = extract::extract(&input, &opts(&["SOL"]), &out).unwrap();
    assert_eq!(m.segments.len(), 2);
    assert_eq!((m.segments[0].from, m.segments[0].to), (SEED + 1, MID));
    assert_eq!((m.segments[1].from, m.segments[1].to), (MID + 1, END));
    let a = Archive::open(&out).unwrap();
    let v = a.verify(None).unwrap();
    assert_eq!(v[0].checkpoints_matched, 2);
    // Loading a later window reads only the interval it needs.
    let files = a.files(Window {
        from_block: Some(MID + 1),
        to_block: None,
    });
    assert_eq!(files.diffs.len(), 1);
    let late = a
        .load(
            &sol(),
            Window {
                from_block: Some(MID + 1),
                to_block: Some(END),
            },
        )
        .unwrap();
    late.verify(ReplayConfig::default()).unwrap();
    let raw_late = raw_files(vec![ck(SEED), mid.clone(), ck(END)], vec![SEED, MID, END])
        .load(
            &sol(),
            Window {
                from_block: Some(MID + 1),
                to_block: Some(END),
            },
        )
        .unwrap();
    same(&late, &raw_late);

    // --from inside the second interval starts at the middle checkpoint;
    // --to between checkpoints ends at the one before it.
    let second = tmp("mid-second");
    let mut range = opts(&["SOL"]);
    range.from_block = Some(MID + 10);
    let m = extract::extract(&input, &range, &second).unwrap();
    assert_eq!((m.from_block, m.to_block), (MID + 1, END));
    assert_eq!(m.checkpoints[0].height, MID);
    let first = tmp("mid-first");
    let mut range = opts(&["SOL"]);
    range.to_block = Some(END - 1);
    let m = extract::extract(&input, &range, &first).unwrap();
    assert_eq!((m.from_block, m.to_block), (SEED + 1, MID));
    Archive::open(&first).unwrap().verify(None).unwrap();

    // Data that stops short: without --to the archive ends at the last
    // checkpoint every stream reaches; with --to it is an error.
    let short_dir = tmp("mid-short-in");
    std::fs::create_dir_all(&short_dir).unwrap();
    let mut short = input.clone();
    for (i, kind) in ["raw_book_diffs", "fills"].iter().enumerate() {
        let all = text(&raw(kind));
        let kept: Vec<&str> = all.lines().take(7_000).collect();
        let p = short_dir.join(format!("short_{kind}.jsonl"));
        std::fs::write(&p, kept.join("\n") + "\n").unwrap();
        if i == 0 {
            short.diffs = vec![p];
        } else {
            short.fills = vec![p];
        }
    }
    let cut = tmp("mid-short");
    let m = extract::extract(&short, &opts(&["SOL"]), &cut).unwrap();
    assert_eq!(m.to_block, MID);
    assert_eq!(m.segments.len(), 1);
    // The shortfall is reported, in the manifest and so in `--json`.
    let short_by = extract::Shortfall {
        unreached: vec![END],
        ended: [("diffs", SEED + 7_000), ("fills", SEED + 7_000)]
            .map(|(s, b)| (s.to_owned(), b))
            .into(),
    };
    assert_eq!(m.short.as_ref(), Some(&short_by));
    assert_eq!(Archive::open(&cut).unwrap().manifest.short, Some(short_by));
    Archive::open(&cut).unwrap().verify(None).unwrap();
    let strict = tmp("mid-strict");
    let mut range = opts(&["SOL"]);
    range.to_block = Some(END);
    assert!(extract::extract(&short, &range, &strict).is_err());

    for d in [&dir, &out, &second, &first, &short_dir, &cut, &strict] {
        let _ = std::fs::remove_dir_all(d);
    }
}

fn gz_bytes(lines: &[&str]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    for l in lines {
        writeln!(e, "{l}").unwrap();
    }
    e.finish().unwrap()
}

/// Audit finding X1 (2026-12-21): without `--to`, a damaged hour in the
/// middle (a cut-off `.gz`) used to end the archive at the checkpoint
/// before it, with no word. Only files that end cleanly may end it early;
/// any decoding error is an error.
#[test]
fn a_damaged_middle_hour_is_an_error_without_to() {
    let dir = tmp("damaged-middle");
    let mid = mid_checkpoint(&dir);
    let all = text(&raw("raw_book_diffs"));
    let lines: Vec<&str> = all.lines().collect();
    let (a, b) = (idx(MID) + 1_000, idx(MID) + 3_000);
    let h1 = dir.join("1.gz");
    let h2 = dir.join("2.gz");
    let h3 = dir.join("3");
    std::fs::write(&h1, gz_bytes(&lines[..a])).unwrap();
    std::fs::write(&h3, lines[b..].join("\n") + "\n").unwrap();
    let whole = gz_bytes(&lines[a..b]);
    for damaged in [false, true] {
        let bytes = if damaged {
            &whole[..whole.len() / 2]
        } else {
            &whole[..]
        };
        std::fs::write(&h2, bytes).unwrap();
        let mut input = fixture_input(&[(MID, mid.clone())]);
        input.diffs = vec![h1.clone(), h2.clone(), h3.clone()];
        let out = tmp("damaged-middle-out");
        let r = extract::extract(&input, &opts(&["SOL"]), &out);
        if damaged {
            let e = r.unwrap_err().to_string();
            assert!(!out.join(extract::MANIFEST).exists());
            // The decoder's error, not a shortfall.
            assert!(!e.contains("does not reach"), "{e}");
        } else {
            let m = r.unwrap();
            assert_eq!((m.to_block, m.segments.len()), (END, 2));
            assert_eq!(m.short, None);
        }
        let _ = std::fs::remove_dir_all(&out);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review objection (2026-12-21): a multi-frame `.zst` cut inside a later
/// frame must fail both an extract without `--to` and a load with no end,
/// not end them at the last checkpoint before the cut.
#[test]
fn a_zst_file_cut_inside_a_later_frame_is_an_error() {
    let dir = tmp("zst-cut");
    let mid = mid_checkpoint(&dir);
    let all = text(&raw("raw_book_diffs"));
    let lines: Vec<String> = all.lines().map(str::to_owned).collect();
    let first = idx(MID) + 2_000;
    let whole = frames::frames_of_lines(&lines, &[first], frames::Check::Good);
    let first_len = frames::frames_of_lines(&lines[..first], &[], frames::Check::Good).len();
    let zst = dir.join("diffs.zst");
    for cut in [None, Some(first_len + (whole.len() - first_len) / 2)] {
        std::fs::write(&zst, &whole[..cut.unwrap_or(whole.len())]).unwrap();
        let mut input = fixture_input(&[(MID, mid.clone())]);
        input.diffs = vec![zst.clone()];
        let out = tmp("zst-cut-out");
        let r = extract::extract(&input, &opts(&["SOL"]), &out);
        let files = NodeFiles {
            diffs: vec![zst.clone()],
            ..raw_files(vec![ck(SEED), mid.clone(), ck(END)], vec![SEED, MID, END])
        };
        let loaded = files.load(&sol(), Window::default());
        if cut.is_some() {
            let e = r.unwrap_err().to_string();
            assert!(e.contains("zstd frame 2"), "{e}");
            let e = loaded.unwrap_err().to_string();
            assert!(e.contains("zstd frame 2"), "{e}");
        } else {
            let m = r.unwrap();
            assert_eq!((m.to_block, m.short), (END, None));
            loaded.unwrap().verify(ReplayConfig::default()).unwrap();
        }
        let _ = std::fs::remove_dir_all(&out);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Line of block `b` in the fixture (every block once, in order).
fn idx(b: u64) -> usize {
    usize::try_from(b - SEED - 1).unwrap()
}

#[test]
fn extract_rejects_a_conflict_hidden_in_a_later_hour() {
    let dir = tmp("late-conflict");
    std::fs::create_dir_all(&dir).unwrap();
    let first = dir.join("9");
    let next = dir.join("10");
    let line =
        |b, t| format!(r#"{{"local_time":"x","block_number":{b},"block_time":"{t}","events":[]}}"#);
    std::fs::write(&first, [line(101, 1), line(102, 2)].join("\n")).unwrap();
    std::fs::write(&next, [line(103, 3), line(101, 4)].join("\n")).unwrap();
    let input = Input {
        diffs: vec![first.clone()],
        fills: vec![first, next],
        checkpoints: vec![(100, ck(SEED)), (102, ck(SEED))],
        ..Input::default()
    };
    let out = dir.join("out");
    let err = extract::extract(&input, &opts(&["SOL"]), &out).unwrap_err();
    assert!(err.to_string().contains("two different copies"), "{err}");
    assert!(!out.join(extract::MANIFEST).exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn refuses_gaps_bad_ranges_and_unknown_archives() {
    // A missing block inside the range is an error, never skipped.
    let dir = tmp("gap-in");
    std::fs::create_dir_all(&dir).unwrap();
    let all = text(&raw("raw_book_diffs"));
    let mut lines: Vec<&str> = all.lines().collect();
    lines.remove(4_321);
    let gap = dir.join("gap_raw_book_diffs.jsonl");
    std::fs::write(&gap, lines.join("\n") + "\n").unwrap();
    let mut input = fixture_input(&[]);
    input.diffs = vec![gap];
    let out = tmp("gap");
    let e = extract::extract(&input, &opts(&["SOL"]), &out).unwrap_err();
    assert!(e.to_string().contains("block"), "{e}");

    // No checkpoint before --from, none after the seed, no coin.
    let o = |f: Option<u64>, t: Option<u64>| Options {
        from_block: f,
        to_block: t,
        ..opts(&["SOL"])
    };
    for (bad, name) in [
        (o(Some(SEED), None), "early"),
        (o(Some(END + 1), None), "late"),
        (o(None, Some(END - 1)), "short"),
        (opts(&[]), "nocoin"),
    ] {
        let p = tmp(name);
        assert!(
            extract::extract(&fixture_input(&[]), &bad, &p).is_err(),
            "{name}"
        );
        let _ = std::fs::remove_dir_all(&p);
    }

    // An archive is written once into an empty directory.
    let good = tmp("good");
    extract::extract(&fixture_input(&[]), &opts(&["SOL"]), &good).unwrap();
    let e = extract::extract(&fixture_input(&[]), &opts(&["SOL"]), &good).unwrap_err();
    assert!(e.to_string().contains("not empty"), "{e}");

    // A reader refuses a version it does not know, another format, and a
    // directory whose extract did not finish (no manifest).
    let man = good.join(extract::MANIFEST);
    let orig = std::fs::read_to_string(&man).unwrap();
    std::fs::write(&man, orig.replace("\"version\": 1", "\"version\": 2")).unwrap();
    let e = Archive::open(&good).unwrap_err().to_string();
    assert!(e.contains("version 2"), "{e}");
    std::fs::write(
        &man,
        orig.replace("hyperghost-archive\"", "something-else\""),
    )
    .unwrap();
    assert!(Archive::open(&good).is_err());
    std::fs::remove_file(&man).unwrap();
    let e = Archive::open(&good).unwrap_err().to_string();
    assert!(e.contains("did not finish"), "{e}");

    // A manifest names files inside its archive only.
    let first = |text: &str| {
        let m: serde_json::Value = serde_json::from_str(text).unwrap();
        m["checkpoints"][0]["path"].as_str().unwrap().to_owned()
    };
    let inside = first(&orig);
    let dir_name = good.file_name().unwrap().to_str().unwrap();
    for path in [
        format!("../{dir_name}/{inside}"),
        format!("checkpoints/../{inside}"),
        good.join(&inside).to_str().unwrap().to_owned(),
    ] {
        assert!(good.join(&path).is_file(), "{path}");
        let quoted = |p: &str| serde_json::to_string(p).unwrap();
        std::fs::write(&man, orig.replace(&quoted(&inside), &quoted(&path))).unwrap();
        let e = Archive::open(&good).unwrap_err().to_string();
        assert!(e.contains("not a path inside the archive"), "{e}");
    }

    // An archive written by 0.12.0 or earlier, under the project's old name.
    std::fs::remove_file(&man).unwrap();
    let old = good.join("hl-replay-archive.json");
    std::fs::write(
        &old,
        orig.replace("hyperghost-archive\"", "hl-replay-archive\""),
    )
    .unwrap();
    let a = Archive::open(&good).unwrap();
    assert!(a.market("SOL").is_ok());
    std::fs::remove_file(&old).unwrap();

    // A coin the archive does not hold.
    std::fs::write(&man, &orig).unwrap();
    let a = Archive::open(&good).unwrap();
    assert!(a.load(&Market::perp("BTC", 5), Window::default()).is_err());
    assert!(a.market("BTC").is_err());

    for d in [&dir, &out, &good] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn command_line_extracts_and_verifies() {
    let bin = env!("CARGO_BIN_EXE_hyperghost");
    let out = tmp("cli");
    let run = |args: &[&str]| std::process::Command::new(bin).args(args).output().unwrap();
    let o = run(&[
        "extract",
        NODE,
        "--coins",
        "SOL",
        "--out",
        out.to_str().unwrap(),
    ]);
    let stdout = String::from_utf8_lossy(&o.stdout);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{stdout}{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(
        stdout.contains(
            "verified SOL: 264238 events, book equal to 1 checkpoint(s); 11939 orders rest at 1260160000"
        ),
        "{stdout}"
    );
    let a = Archive::open(&out).unwrap();
    assert_eq!(a.manifest.verified.len(), 1);
    assert_eq!(a.manifest.sz_decimals["SOL"], 2);

    // A coin with no known szDecimals needs --sz-decimals or --info.
    let other = tmp("cli-other");
    let o = run(&[
        "extract",
        NODE,
        "--coins",
        "ZZZ",
        "--out",
        other.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("szDecimals"));
    let o = run(&[
        "extract",
        NODE,
        "--coins",
        "SOL",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(
        o.status.code(),
        Some(2),
        "existing archive must not be overwritten"
    );
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_dir_all(&other);
}

/// Files named on the command line, with checkpoints in a directory under
/// names that carry only their height; and a layout made of symlinks.
#[test]
fn command_line_named_files_and_symlinks() {
    let bin = env!("CARGO_BIN_EXE_hyperghost");
    let run = |args: &[&str]| std::process::Command::new(bin).args(args).output().unwrap();
    let cks = tmp("cli-cks");
    std::fs::create_dir_all(&cks).unwrap();
    for h in [SEED, END] {
        std::fs::copy(ck(h), cks.join(format!("l4_{h}.json.gz"))).unwrap();
    }
    let out = tmp("cli-named");
    let o = run(&[
        "extract",
        "--diffs",
        raw("raw_book_diffs").to_str().unwrap(),
        "--fills",
        raw("fills").to_str().unwrap(),
        "--checkpoints",
        cks.to_str().unwrap(),
        "--coins",
        "SOL",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );

    #[cfg(unix)]
    {
        let links = tmp("cli-links");
        std::fs::create_dir_all(&links).unwrap();
        for p in [raw("raw_book_diffs"), raw("fills"), ck(SEED), ck(END)] {
            std::os::unix::fs::symlink(&p, links.join(p.file_name().unwrap())).unwrap();
        }
        let linked = tmp("cli-linked");
        let o = run(&[
            "extract",
            links.to_str().unwrap(),
            "--coins",
            "SOL",
            "--out",
            linked.to_str().unwrap(),
        ]);
        assert_eq!(
            o.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
        let _ = std::fs::remove_dir_all(&links);
        let _ = std::fs::remove_dir_all(&linked);
    }
    for d in [&cks, &out] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// Review finding R1 (2026-12-21): without `--to`, a block missing in the
/// middle of the diffs was taken for the end of the data, and the archive
/// ended at the checkpoint before it with exit 0. Blocks after it are in
/// the files, so it is a gap: an error, as `check` says.
#[test]
fn a_gap_in_the_middle_is_an_error_without_to() {
    let dir = tmp("mid-gap");
    let mid = mid_checkpoint(&dir);
    let all = text(&raw("raw_book_diffs"));
    let gap = MID + 1_000;
    let kept: Vec<&str> = all
        .lines()
        .enumerate()
        .filter(|&(i, _)| i != idx(gap))
        .map(|(_, l)| l)
        .collect();
    let diffs = dir.join("diffs.jsonl");
    std::fs::write(&diffs, kept.join("\n") + "\n").unwrap();
    let mut input = fixture_input(&[(MID, mid)]);
    input.diffs = vec![diffs];
    let out = tmp("mid-gap-out");
    let e = extract::extract(&input, &opts(&["SOL"]), &out)
        .unwrap_err()
        .to_string();
    assert!(e.contains(&format!("block {gap} is missing")), "{e}");
    assert!(!out.join(extract::MANIFEST).exists());
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review finding R1 (2026-12-21): a malformed last line was skipped in any
/// file, so a bad record ending a `.zst` hour vanished and the extract
/// succeeded. Only an unterminated last line of a plain file (one the node
/// may still be writing) is skipped now; a `.zst` or `.gz` hour is
/// finished, and a line with its newline was written whole.
#[test]
fn a_malformed_last_line_is_skipped_only_while_a_plain_file_grows() {
    let dir = tmp("bad-tail");
    std::fs::create_dir_all(&dir).unwrap();
    let all = text(&raw("raw_book_diffs"));
    let bad_line = all.lines().count() + 1;
    // The other cases, on small files: `check_fixture`.
    for (name, terminated, ok) in [("diffs", false, true), ("diffs.zst", true, false)] {
        let mut body = all.clone() + r#"{"local_time":"x","block_number":"#;
        if terminated {
            body.push('\n');
        }
        let p = dir.join(name);
        let bytes = if name == "diffs.zst" {
            frames::frame(body.as_bytes(), frames::Check::Good)
        } else {
            body.into_bytes()
        };
        std::fs::write(&p, bytes).unwrap();
        let mut input = fixture_input(&[]);
        input.diffs = vec![p.clone()];
        let out = tmp("bad-tail-out");
        let r = extract::extract(&input, &opts(&["SOL"]), &out);
        if ok {
            assert_eq!(r.unwrap().to_block, END);
        } else {
            let e = r.unwrap_err().to_string();
            assert!(
                e.contains(&format!("line {bad_line}")),
                "{name} {terminated}: {e}"
            );
        }
        let _ = std::fs::remove_dir_all(&out);
        std::fs::remove_file(p).unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Audit finding N9: on the command line, an extract that stops before a
/// checkpoint the data does not reach says so on stderr, `--json` or not.
#[test]
fn command_line_warns_of_checkpoints_beyond_the_data() {
    let bin = env!("CARGO_BIN_EXE_hyperghost");
    let cks = tmp("cli-beyond-cks");
    std::fs::create_dir_all(&cks).unwrap();
    let beyond = END + 10_000;
    for (h, from) in [(SEED, SEED), (END, END), (beyond, END)] {
        std::fs::copy(ck(from), cks.join(format!("l4_{h}.json.gz"))).unwrap();
    }
    for json in [false, true] {
        let out = tmp("cli-beyond");
        let (diffs, fills) = (raw("raw_book_diffs"), raw("fills"));
        let mut args = vec![
            "extract",
            "--diffs",
            diffs.to_str().unwrap(),
            "--fills",
            fills.to_str().unwrap(),
            "--checkpoints",
            cks.to_str().unwrap(),
            "--coins",
            "SOL",
            "--no-verify",
            "--out",
            out.to_str().unwrap(),
        ];
        if json {
            args.push("--json");
        }
        let o = std::process::Command::new(bin)
            .args(&args)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(0), "{stderr}");
        assert!(
            stderr.contains(&format!(
                "warning: the data ends before checkpoint(s) [{beyond}] \
                 (diffs at block {END}, fills at block {END}); the archive stops at block {END}"
            )),
            "{stderr}"
        );
        assert_eq!(Archive::open(&out).unwrap().manifest.to_block, END);
        let _ = std::fs::remove_dir_all(&out);
    }
    let _ = std::fs::remove_dir_all(&cks);
}

#[test]
fn archive_intervals_must_cover_the_declared_checkpoints_once() {
    let dir = tempfile::tempdir().unwrap();
    let mid = mid_checkpoint(dir.path());
    let out = dir.path().join("archive");
    let m = extract::extract(&fixture_input(&[(MID, mid)]), &opts(&["SOL"]), &out).unwrap();
    let path = out.join(extract::MANIFEST);
    for damage in [
        "omitted", "repeated", "empty", "shifted", "seed", "end", "counts",
    ] {
        let mut broken = m.clone();
        match damage {
            "omitted" => {
                broken.segments.pop();
            }
            "repeated" => broken.segments[1] = broken.segments[0].clone(),
            "empty" => broken.segments.clear(),
            "shifted" => broken.segments[1].from += 1,
            "seed" => broken.from_block = 0,
            "end" => broken.to_block -= 1,
            "counts" => broken.segments[0].fills.blocks -= 1,
            _ => unreachable!(),
        }
        std::fs::write(&path, serde_json::to_vec(&broken).unwrap()).unwrap();
        if let Ok(a) = Archive::open(&out) {
            panic!(
                "{damage} interval accepted, verification returned {:?}",
                a.verify(None)
            );
        }
    }
}

#[test]
fn archive_refuses_conflicting_copies_of_a_selected_checkpoint() {
    let tmp = tempfile::tempdir().unwrap();
    let other = tmp.path().join("copy.json");
    let out = tmp.path().join("archive");
    let input = fixture_input(&[(SEED, other.clone())]);
    std::fs::write(&other, r#"[["SOL",[[],[]]]]"#).unwrap();
    let result = extract::extract(&input, &opts(&["SOL"]), &out);
    assert!(result.is_err_and(|e| e.to_string().contains("conflicting checkpoints")));
    assert!(!out.join(extract::MANIFEST).exists());

    // Compression and path are not part of the checkpoint.
    std::fs::write(&other, text(&ck(SEED))).unwrap();
    extract::extract(&input, &opts(&["SOL"]), tmp.path().join("ok")).unwrap();
}
