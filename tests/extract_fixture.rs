//! `hl-replay extract` (ROADMAP M28) on the committed node fixture: the
//! archive replays to exactly what the raw files replay to, other coins'
//! events are dropped without touching the kept ones, ranges are cut at
//! checkpoints, and a damaged or unknown archive is refused.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use hl_replay::extract::{self, Archive, Input, Options};
use hl_replay::replay::ReplayConfig;
use hl_replay::snapshot::{self, At};
use hl_replay::source::{Loaded, Market, NodeFiles, Source, Window};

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
    hl_replay::node::open(p)
        .unwrap()
        .read_to_string(&mut s)
        .unwrap();
    s
}

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hlr-extract-{tag}-{}", std::process::id()));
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
    let r = hl_replay::check::check(&out).unwrap();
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
    Archive::open(&cut).unwrap().verify(None).unwrap();
    let strict = tmp("mid-strict");
    let mut range = opts(&["SOL"]);
    range.to_block = Some(END);
    assert!(extract::extract(&short, &range, &strict).is_err());

    for d in [&dir, &out, &second, &first, &short_dir, &cut, &strict] {
        let _ = std::fs::remove_dir_all(d);
    }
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
        orig.replace("hl-replay-archive\"", "something-else\""),
    )
    .unwrap();
    assert!(Archive::open(&good).is_err());
    std::fs::remove_file(&man).unwrap();
    let e = Archive::open(&good).unwrap_err().to_string();
    assert!(e.contains("did not finish"), "{e}");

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
    let bin = env!("CARGO_BIN_EXE_hl-replay");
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
        stdout.contains("verified SOL: 264238 events, book equal to 1 checkpoint(s)"),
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
    let bin = env!("CARGO_BIN_EXE_hl-replay");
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
