//! M27: `hyperghost check` on the committed node fixture, and on copies of
//! it with injected gaps, rewinds, conflicting copies and cut-off lines,
//! laid out as a node writes them (`node_*_by_block/hourly/{date}/{hour}`).

#![allow(clippy::many_single_char_names)]

#[path = "data/zst/frames.rs"]
mod frames;

use std::io::Read;
use std::path::{Path, PathBuf};

use hyperghost::Scale;
use hyperghost::check::{CheckReport, ClosingBooks, Stream, WindowReader, check, check_with};
use hyperghost::node::{NodeReader, read_checkpoint_file, verified_replay};
use hyperghost::replay::ReplayConfig;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const SEED: u64 = 1_260_150_000;
const END: u64 = 1_260_160_000;

fn lines(kind: &str) -> Vec<String> {
    let path = format!("{DIR}/sol_{}_{END}_node_{kind}.jsonl.gz", SEED + 1);
    let mut s = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap())
        .read_to_string(&mut s)
        .unwrap();
    s.lines().map(str::to_owned).collect()
}

/// Line of block `b` (the fixture has every block once, in order).
fn idx(b: u64) -> usize {
    usize::try_from(b - SEED - 1).unwrap()
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let p =
            std::env::temp_dir().join(format!("hyperghost-check-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        for h in [SEED, END] {
            std::fs::copy(
                format!("{DIR}/sol_{h}_l4_checkpoint.json.gz"),
                p.join(format!("sol_{h}_l4_checkpoint.json.gz")),
            )
            .unwrap();
        }
        Self(p)
    }

    /// Write `lines` as hour `hour` of stream `kind` (`raw_book_diffs`,
    /// `fills`).
    fn hour(&self, kind: &str, hour: u32, lines: &[String]) -> PathBuf {
        let d = self.0.join(format!("node_{kind}_by_block/hourly/20261216"));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(hour.to_string());
        let mut body = lines.join("\n");
        body.push('\n');
        std::fs::write(&p, body).unwrap();
        p
    }

    fn check(&self) -> CheckReport {
        check(&self.0).unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stream(r: &CheckReport, s: Stream) -> &hyperghost::check::StreamReport {
    r.streams.iter().find(|x| x.stream == s).unwrap()
}

/// Replay the whole fixture window through `WindowReader` and
/// `NodeReader`, checked against the closing checkpoint.
fn replay(diffs: &[PathBuf], fills: &[PathBuf]) {
    let to = END;
    let scale = Scale::perp(2);
    let data = NodeReader::new("SOL", scale)
        .blocks(Some(SEED + 1), Some(to))
        .read(
            WindowReader::new(diffs, SEED + 1, to).into_buf_read(),
            WindowReader::new(fills, SEED + 1, to).into_buf_read(),
        )
        .unwrap();
    assert_eq!(data.blocks, Some((SEED + 1, to)));
    let cps = vec![
        read_checkpoint_file(
            format!("{DIR}/sol_{SEED}_l4_checkpoint.json.gz"),
            "SOL",
            scale,
            Some(SEED),
        )
        .unwrap(),
        read_checkpoint_file(
            format!("{DIR}/sol_{END}_l4_checkpoint.json.gz"),
            "SOL",
            scale,
            Some(END),
        )
        .unwrap(),
    ];
    let (_, rep) = verified_replay(&data, &cps, ReplayConfig::default()).unwrap();
    assert_eq!(rep.checkpoints_checked, cps.len() - 1);
}

#[test]
fn committed_fixture_is_clean_with_one_window() {
    let r = check(DIR).unwrap();
    assert_eq!(r.problems, 0, "{}", r.to_text());
    assert_eq!(r.streams.len(), 2);
    for s in &r.streams {
        assert_eq!((s.first_block, s.last_block), (Some(SEED + 1), Some(END)));
        assert_eq!(s.blocks, 10_000);
        assert!(s.missing.is_empty() && s.rewinds.is_empty() && s.conflicts.is_empty());
    }
    assert_eq!(r.windows.len(), 1);
    let w = &r.windows[0];
    assert_eq!((w.from, w.to, w.checkpoint), (SEED + 1, END, SEED));
    assert_eq!(w.verify_at, vec![END]);
    assert_eq!(w.from_time.as_deref(), Some("2026-12-16T19:16:30.966Z"));
    assert_eq!(w.to_time.as_deref(), Some("2026-12-16T19:28:19.423Z"));
    // JSON for scripts carries the same.
    let j: serde_json::Value = serde_json::to_value(&r).unwrap();
    assert_eq!(j["windows"][0]["from"], SEED + 1);
    assert_eq!(j["streams"][0]["stream"], "diffs");
    assert_eq!(j["windows"][0]["closing"]["orders"], 11_939);
    let line = format!("verify at {END}; 11939 orders rest at {END}\n");
    assert!(r.to_text().contains(&line), "{}", r.to_text());
}

/// The count at the end of a window: every coin of the closing checkpoint,
/// without untriggered stops, wherever that file is; and a file that can't
/// be counted is a note, not a wrong number.
#[test]
fn a_window_counts_the_orders_of_its_closing_checkpoint() {
    let dir = Dir::new("closing");
    dir.hour("raw_book_diffs", 9, &lines("raw_book_diffs"));
    dir.hour("fills", 9, &lines("fills"));
    let ck = dir.0.join(format!("sol_{END}_l4_checkpoint.json.gz"));
    std::fs::remove_file(ck).unwrap();
    let elsewhere = Dir::new("closing-ck");
    for h in [SEED, END] {
        let p = elsewhere.0.join(format!("sol_{h}_l4_checkpoint.json.gz"));
        std::fs::remove_file(p).unwrap();
    }
    let order = |oid: u64, side: &str, trigger: bool| {
        format!(
            r#"{{"coin":"X","side":"{side}","limitPx":"1.0","sz":"1.0","oid":{oid},"isTrigger":{trigger}}}"#
        )
    };
    let books = format!(
        r#"[["SOL",[[{}],[{},{}]]],["BTC",[[["0x0",{}]],[]]]]"#,
        order(1, "B", false),
        order(2, "A", false),
        order(3, "A", true),
        order(4, "B", false),
    );
    let closing = elsewhere.0.join(format!("{END}_l4_snapshot.json"));
    let run = |text: &str| {
        std::fs::write(&closing, text).unwrap();
        let r = check_with(&dir.0, Some(&elsewhere.0)).unwrap();
        assert_eq!((r.problems, r.windows.len()), (0, 1), "{}", r.to_text());
        r
    };
    for text in [books.clone(), format!("[{END}, {books}]")] {
        let r = run(&text);
        let want = ClosingBooks {
            books: 2,
            orders: 3,
        };
        assert_eq!(r.windows[0].closing, Some(want));
        let line = format!("; 3 orders rest at {END} in 2 books\n");
        assert!(r.to_text().contains(&line), "{}", r.to_text());
    }
    for (text, why) in [
        (format!("[{SEED}, {books}]"), "says 1260150000"),
        ("[[".to_owned(), "EOF"),
    ] {
        let r = run(&text);
        assert_eq!(r.windows[0].closing, None);
        assert!(!r.to_text().contains("orders rest at"), "{}", r.to_text());
        assert!(
            r.notes
                .iter()
                .any(|n| n.contains("not counted") && n.contains(why)),
            "{:?}",
            r.notes
        );
    }
}

/// With a file per coin, several L4 files are at the closing height. One is
/// counted, the first by path, and a note names the rest: no coin is counted
/// twice, and none is left out without a word.
#[test]
fn a_second_checkpoint_at_the_closing_height_is_named_as_not_counted() {
    let dir = Dir::new("per-coin");
    dir.hour("raw_book_diffs", 9, &lines("raw_book_diffs"));
    dir.hour("fills", 9, &lines("fills"));
    let btc = format!("btc_{END}_l4_checkpoint.json");
    let order = r#"{"coin":"BTC","side":"B","limitPx":"1.0","sz":"1.0","oid":1,"isTrigger":false}"#;
    std::fs::write(dir.0.join(&btc), format!(r#"[["BTC",[[{order}],[]]]]"#)).unwrap();
    let r = dir.check();
    assert_eq!((r.problems, r.windows.len()), (0, 1), "{}", r.to_text());
    let want = ClosingBooks {
        books: 1,
        orders: 1,
    };
    assert_eq!(r.windows[0].closing, Some(want));
    // One order: "rests", not "rest".
    let text = r.to_text();
    let line = format!("verify at {END}; 1 order rests at {END}\n");
    assert!(text.contains(&line), "{text}");
    let note = format!(
        "note: {btc}: the only checkpoint read for the orders resting at {END}; \
         not counted: sol_{END}_l4_checkpoint.json.gz\n"
    );
    assert!(text.contains(&note), "{text}");

    // A file listed twice, under the data and in `--checkpoints`, is one
    // file: read by one path, it is not named as left out by the other.
    let more = dir.0.join("more");
    std::fs::create_dir(&more).unwrap();
    std::fs::rename(dir.0.join(&btc), more.join(&btc)).unwrap();
    let r = check_with(&dir.0, Some(&more)).unwrap();
    assert_eq!(r.windows[0].closing, Some(want));
    let twice = r.checkpoints.iter().filter(|c| c.path.ends_with(&btc));
    assert_eq!(twice.count(), 2, "{}", r.to_text());
    let left_out = format!("not counted: sol_{END}_l4_checkpoint.json.gz");
    let notes: Vec<_> = r.notes.iter().filter(|n| n.contains("counted")).collect();
    assert!(
        notes.len() == 1 && notes[0].ends_with(&left_out),
        "{notes:?}"
    );
}

/// `check data --checkpoints ck`, both relative to the working directory,
/// lists `ck/1260160000.json.gz` and must count that file, not the other
/// book that `data/ck/1260160000.json.gz` happens to be.
#[test]
fn the_count_is_of_the_checkpoint_that_is_listed() {
    let top = Dir::new("listed");
    let (data, ck) = (top.0.join("data"), top.0.join("ck"));
    std::fs::create_dir_all(data.join("ck")).unwrap();
    std::fs::create_dir(&ck).unwrap();
    for kind in ["raw_book_diffs", "fills"] {
        let f = format!("sol_{}_{END}_node_{kind}.jsonl.gz", SEED + 1);
        std::fs::copy(format!("{DIR}/{f}"), data.join(f)).unwrap();
    }
    for h in [SEED, END] {
        let book = top.0.join(format!("sol_{h}_l4_checkpoint.json.gz"));
        std::fs::rename(book, ck.join(format!("{h}.json.gz"))).unwrap();
    }
    // Under the data, the seed's book by the closing one's name: `check`
    // does not take a name like this for a checkpoint there.
    let other = data.join(format!("ck/{END}.json.gz"));
    std::fs::copy(ck.join(format!("{SEED}.json.gz")), other).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .current_dir(&top.0)
        .args(["check", "data", "--checkpoints", "ck"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let line = format!("verify at {END}; 11939 orders rest at {END}\n");
    assert!(text.contains(&line), "{text}");
}

#[test]
fn hours_are_read_in_numeric_order_and_replay_across_files() {
    let (d, f) = (lines("raw_book_diffs"), lines("fills"));
    let dir = Dir::new("hours");
    let cut = idx(SEED + 4_000);
    // Hours 9 and 10: a name sort would read 10 first.
    let d9 = dir.hour("raw_book_diffs", 9, &d[..cut]);
    let d10 = dir.hour("raw_book_diffs", 10, &d[cut..]);
    let f9 = dir.hour("fills", 9, &f[..cut]);
    let f10 = dir.hour("fills", 10, &f[cut..]);
    let r = dir.check();
    assert_eq!(r.problems, 0, "{}", r.to_text());
    let s = stream(&r, Stream::Diffs);
    assert_eq!(s.files[0].hour.as_deref(), Some("20261216/9"));
    assert_eq!(s.files[1].hour.as_deref(), Some("20261216/10"));
    assert_eq!(r.windows.len(), 1);
    replay(&[d9, d10], &[f9, f10]);
}

#[test]
fn gap_in_one_stream_is_reported_and_splits_the_usable_blocks() {
    let (mut d, f) = (lines("raw_book_diffs"), lines("fills"));
    let dir = Dir::new("gap");
    // A writer stall: 985 blocks of diffs lost (node #154).
    let (a, z) = (SEED + 3_001, SEED + 3_985);
    d.drain(idx(a)..=idx(z));
    dir.hour("raw_book_diffs", 19, &d);
    dir.hour("fills", 19, &f);
    let r = dir.check();
    let s = stream(&r, Stream::Diffs);
    assert_eq!(s.missing_blocks, 985);
    assert_eq!((s.missing[0].from, s.missing[0].to), (a, z));
    assert_eq!(s.files[0].missing_inside, 985);
    assert_eq!(r.mismatch_count, 1);
    assert_eq!(r.mismatches[0].present_in, vec![Stream::Fills]);
    assert_eq!(r.mismatches[0].missing_in, vec![Stream::Diffs]);
    assert!(r.problems >= 2);
    // Usable on both sides of the gap, but neither side lies between two
    // checkpoints, so nothing can be replayed and verified.
    let usable: Vec<(u64, u64)> = r.usable.iter().map(|u| (u.from, u.to)).collect();
    assert_eq!(usable, vec![(SEED + 1, a - 1), (z + 1, END)]);
    assert!(r.windows.is_empty());
    assert_eq!(r.unverifiable_blocks, 10_000 - 985);
    // The reader passes the part before the gap line for line, and refuses
    // a range that crosses it.
    let dp = dir
        .0
        .join("node_raw_book_diffs_by_block/hourly/20261216/19");
    let mut s = String::new();
    WindowReader::new([&dp], SEED + 1, a - 1)
        .read_to_string(&mut s)
        .unwrap();
    let want = d[..idx(a)].join("\n") + "\n";
    assert_eq!(s, want);
    let mut s = String::new();
    let mut reader = WindowReader::new([&dp], SEED + 1, END);
    let e = reader.read_to_string(&mut s).unwrap_err();
    assert!(
        e.to_string().contains(&format!("block {a} is missing")),
        "{e}"
    );
    // Blocks after it are in the file: a gap, not the end of the data
    // (review finding R1, 2026-12-21).
    assert_eq!(reader.ran_out(), None);
    // Past the end of the file, the data ran out.
    let mut reader = WindowReader::new([&dp], z + 1, END + 3);
    let e = reader.read_to_string(&mut s).unwrap_err();
    assert!(e.to_string().contains("not in the files"), "{e}");
    assert_eq!(reader.ran_out(), Some(END + 1));

    // A checkpoint after the gap (only its name is read here) starts a
    // window that runs to the closing one.
    let mid = z + 1_000;
    std::fs::copy(
        format!("{DIR}/sol_{END}_l4_checkpoint.json.gz"),
        dir.0.join(format!("sol_{mid}_l4_checkpoint.json.gz")),
    )
    .unwrap();
    let r = dir.check();
    assert_eq!(r.windows.len(), 1);
    let w = &r.windows[0];
    assert_eq!((w.from, w.to, w.checkpoint), (mid + 1, END, mid));
    assert_eq!(w.verify_at, vec![END]);
    assert_eq!(r.unverifiable_blocks, (a - 1 - SEED) + 1_000);
}

#[test]
fn rewind_with_identical_copies_is_a_note_and_replays_exactly() {
    let (d, f) = (lines("raw_book_diffs"), lines("fills"));
    let dir = Dir::new("rewind");
    // node #136: output restarts 213 blocks back, in the same file. The
    // rewritten lines get a new local_time; content is the same.
    let at = idx(SEED + 5_213);
    let back = idx(SEED + 5_001);
    let rewound = |v: &[String]| -> Vec<String> {
        let mut out: Vec<String> = v[..=at].to_vec();
        out.extend(v[back..].iter().map(|l| {
            l.replacen(
                "\"local_time\":\"2026-12-16T19",
                "\"local_time\":\"2026-12-16T20",
                1,
            )
        }));
        out
    };
    let dp = dir.hour("raw_book_diffs", 19, &rewound(&d));
    let fp = dir.hour("fills", 19, &rewound(&f));
    let r = dir.check();
    assert_eq!(r.problems, 0, "{}", r.to_text());
    let s = stream(&r, Stream::Diffs);
    assert_eq!(s.rewind_count, 1);
    let rw = &s.rewinds[0];
    assert_eq!(
        (rw.after, rw.block, rw.line),
        (SEED + 5_213, SEED + 5_001, at + 2)
    );
    assert_eq!(s.repeats, 213);
    assert_eq!(s.conflict_count, 0);
    assert!(r.notes.iter().any(|n| n.contains("rewind")));
    assert_eq!(r.windows.len(), 1);
    assert_eq!((r.windows[0].from, r.windows[0].to), (SEED + 1, END));
    // NodeReader alone refuses the repeated blocks; through WindowReader
    // the window replays and matches the closing checkpoint.
    assert!(
        NodeReader::new("SOL", Scale::perp(2))
            .read_files(&dp, &fp)
            .is_err()
    );
    replay(&[dp], &[fp]);
}

#[test]
fn rewind_with_a_different_copy_is_a_conflict_and_never_merged() {
    let (d, f) = (lines("raw_book_diffs"), lines("fills"));
    let dir = Dir::new("conflict");
    let at = idx(SEED + 5_213);
    let back = idx(SEED + 5_001);
    let bad = SEED + 5_100;
    let mut dd: Vec<String> = d[..=at].to_vec();
    for (i, l) in d[back..].iter().enumerate() {
        if back + i == idx(bad) {
            // Same block, one size changed.
            let l2 = l.replacen("\"sz\":\"", "\"sz\":\"9", 1);
            assert_ne!(&l2, l);
            dd.push(l2);
        } else {
            dd.push(l.clone());
        }
    }
    let mut ff: Vec<String> = f[..=at].to_vec();
    ff.extend_from_slice(&f[back..]);
    let dp = dir.hour("raw_book_diffs", 19, &dd);
    dir.hour("fills", 19, &ff);
    let r = dir.check();
    let s = stream(&r, Stream::Diffs);
    assert_eq!(s.conflicts, vec![bad]);
    assert_eq!(s.conflict_count, 1);
    assert!(r.problems >= 1);
    let usable: Vec<(u64, u64)> = r.usable.iter().map(|u| (u.from, u.to)).collect();
    assert_eq!(usable, vec![(SEED + 1, bad - 1), (bad + 1, END)]);
    assert!(r.windows.is_empty());
    let mut s = String::new();
    let e = WindowReader::new([&dp], SEED + 1, END)
        .read_to_string(&mut s)
        .unwrap_err();
    assert!(e.to_string().contains("two different copies"), "{e}");
}

#[test]
fn cut_off_last_line_is_skipped_and_one_mid_file_is_not() {
    let (d, f) = (lines("raw_book_diffs"), lines("fills"));
    // The node still writing: the last line ends mid-object.
    let dir = Dir::new("tail");
    let mut dd = d.clone();
    let last = dd.pop().unwrap();
    dd.push(last[..last.len() / 2].to_owned());
    let hour = dir.hour("raw_book_diffs", 19, &dd);
    // Without its newline: a line with one was written whole.
    let body = std::fs::read_to_string(&hour).unwrap();
    std::fs::write(&hour, body.trim_end()).unwrap();
    dir.hour("fills", 19, &f);
    let r = dir.check();
    let s = stream(&r, Stream::Diffs);
    assert!(s.files[0].truncated_tail);
    assert_eq!(s.malformed_count, 0);
    assert_eq!(s.last_block, Some(END - 1));
    // Streams that end at different blocks are not a mismatch: recordings stop unevenly.
    assert_eq!(r.mismatch_count, 0);
    // The closing checkpoint is now out of reach: no verified window.
    assert_eq!((r.usable[0].from, r.usable[0].to), (SEED + 1, END - 1));
    assert!(r.windows.is_empty());
    assert!(r.notes.iter().any(|n| n.contains("cut-off")));

    // The same cut in the middle of a file: its blocks are unusable.
    let dir = Dir::new("mid");
    let mut dd = d.clone();
    let i = idx(SEED + 2_000);
    dd[i] = dd[i][..dd[i].len() / 2].to_owned();
    dir.hour("raw_book_diffs", 19, &dd);
    dir.hour("fills", 19, &f);
    let r = dir.check();
    let s = stream(&r, Stream::Diffs);
    assert_eq!(s.malformed_count, 1);
    assert_eq!(s.malformed[0].line, i + 1);
    assert!(r.windows.is_empty());
    assert!(r.problems >= 2);
}

#[test]
fn junk_empty_and_missing_streams_do_not_panic() {
    let dir = Dir::new("junk");
    let d = dir.0.join("node_raw_book_diffs_by_block/hourly/20261216");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("1"), "").unwrap();
    std::fs::write(
        d.join("2"),
        "not json\n{\"block_number\":\"x\"}\n\u{0}\u{1}\n",
    )
    .unwrap();
    std::fs::write(d.join("3.gz"), "not gzip").unwrap();
    std::fs::write(
        d.join("4"),
        "{\"block_time\":\"bad\",\"block_number\":18446744073709551615,\"events\":[]}\n",
    )
    .unwrap();
    let r = dir.check();
    assert!(r.windows.is_empty());
    assert!(r.problems > 0);
    assert!(r.notes.iter().any(|n| n.contains("no fills files")));
    let s = stream(&r, Stream::Diffs);
    assert!(s.files.iter().any(|f| f.error.is_some()));
    let _ = r.to_text();
    assert!(check(Path::new("/nonexistent/hyperghost")).is_err());
}

#[test]
fn window_checks_rewinds_even_after_the_requested_end() {
    let dir = Dir::new("late-rewind");
    let line = |b, t| format!(r#"{{"block_number":{b},"block_time":"{t}","events":[]}}"#);
    let first = line(101, 1);
    let last = line(102, 2);
    let head = dir.hour("fills", 9, &[first.clone(), last.clone(), line(103, 3)]);
    let repeat = dir.hour("fills", 10, std::slice::from_ref(&first));
    let mut output = String::new();
    WindowReader::new([&head, &repeat], 101, 102)
        .read_to_string(&mut output)
        .unwrap();
    assert_eq!(output, format!("{first}\n{last}\n"));

    // Extracts consume exactly the requested number of lines, without
    // asking for EOF. Fail before delivering the final block.
    let conflict = dir.hour("fills", 10, &[line(101, 4)]);
    let mut window = WindowReader::new([head, conflict], 101, 102).into_buf_read();
    let mut row = String::new();
    std::io::BufRead::read_line(&mut window, &mut row).unwrap();
    let err = std::io::BufRead::read_line(&mut window, &mut row).unwrap_err();
    assert!(err.to_string().contains("two different copies"), "{err}");
}

/// Files are read ahead of the one being passed, each by its own thread.
/// What comes out is what reading them one after another gives: blocks in
/// order, the first error in file order, a copy checked wherever it sits.
#[test]
fn window_over_many_hours_reads_ahead_in_file_order() {
    let dir = Dir::new("read-ahead");
    let line = |b: u64, t: u64| format!(r#"{{"block_number":{b},"block_time":"{t}","events":[]}}"#);
    let hour = |h: u64| -> Vec<String> { (0..3).map(|i| line(100 + h * 3 + i, h)).collect() };
    let mut files = Vec::new();
    let mut want = String::new();
    for h in 0..8 {
        let mut rows = hour(h);
        want.extend(rows.iter().map(|r| format!("{r}\n")));
        if h == 5 {
            // A restart rewrote a block of the first hour, unchanged.
            rows.push(line(101, 0));
        }
        files.push(dir.hour("fills", u32::try_from(h).unwrap(), &rows));
    }
    let mut out = String::new();
    WindowReader::new(&files, 100, 123)
        .read_to_string(&mut out)
        .unwrap();
    assert_eq!(out, want);

    // A differing copy in the last file fails the window before its final
    // block is passed, and is named by its file and line.
    let mut rows = hour(7);
    rows.push(line(101, 9));
    files[7] = dir.hour("fills", 7, &rows);
    let mut out = String::new();
    let err = WindowReader::new(&files, 100, 123)
        .read_to_string(&mut out)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("line 4: block 101 has two different copies")
            && err.starts_with(&*files[7].to_string_lossy()),
        "{err}"
    );
    assert!(!out.contains(&line(123, 7)), "final block passed");

    // An earlier file's error comes first, though the later file was read
    // while it was still being passed.
    let mut rows = hour(2);
    rows.insert(1, "not json".to_owned());
    files[2] = dir.hour("fills", 2, &rows);
    let err = WindowReader::new(&files, 100, 123)
        .read_to_string(&mut String::new())
        .unwrap_err()
        .to_string();
    assert!(
        err.starts_with(&*files[2].to_string_lossy()) && err.contains("line 2"),
        "{err}"
    );

    // A narrow window still sees a copy in a file read only for copies.
    files[0] = dir.hour("fills", 0, &[line(99, 0), line(104, 8)]);
    let err = WindowReader::new(&files[..2], 103, 104)
        .read_to_string(&mut String::new())
        .unwrap_err()
        .to_string();
    assert!(err.contains("block 104 has two different copies"), "{err}");
}

/// Review of PR 144: the reading thread dropped the window lines it held
/// when it met a damaged line, so the lines before the damage were never
/// passed or checked, and a conflict among them was reported as the later
/// damage.
#[test]
fn window_lines_before_a_damaged_line_are_passed_and_checked_first() {
    let dir = Dir::new("before-damage");
    let line = |b: u64, t: u64| format!(r#"{{"block_number":{b},"block_time":"{t}","events":[]}}"#);
    let bad = "not json".to_owned();
    let rows = [
        line(100, 0),
        line(101, 1),
        line(101, 9),
        bad.clone(),
        line(102, 2),
    ];
    let file = dir.hour("fills", 1, &rows);
    let mut out = String::new();
    let err = WindowReader::new([&file], 100, 102)
        .read_to_string(&mut out)
        .unwrap_err()
        .to_string();
    assert_eq!(out, format!("{}\n{}\n", rows[0], rows[1]));
    assert!(
        err.contains("line 3: block 101 has two different copies"),
        "{err}"
    );

    // Without the conflict, the lines before the damage are still passed.
    let rows = [line(100, 0), line(101, 1), bad, line(102, 2)];
    let file = dir.hour("fills", 1, &rows);
    let mut out = String::new();
    let err = WindowReader::new([&file], 100, 102)
        .read_to_string(&mut out)
        .unwrap_err()
        .to_string();
    assert_eq!(out, format!("{}\n{}\n", rows[0], rows[1]));
    assert!(err.contains("line 3"), "{err}");
}

/// Window lines cross from the reading thread in batches; a line longer
/// than a batch is passed whole, and a reader dropped early leaves nothing
/// waiting.
#[test]
fn window_passes_long_lines_whole_and_can_be_dropped_early() {
    let dir = Dir::new("long-lines");
    let line = |b: u64, n: usize| {
        format!(
            r#"{{"local_time":"x","block_time":"{b}","block_number":{b},"events":[{}]}}"#,
            vec!["0"; n].join(",")
        )
    };
    let rows: Vec<String> = (0..40)
        .map(|i| line(200 + i, if i % 3 == 0 { 200_000 } else { 7 }))
        .collect();
    let file = dir.hour("fills", 1, &rows);
    let mut out = String::new();
    WindowReader::new([&file], 200, 239)
        .read_to_string(&mut out)
        .unwrap();
    assert_eq!(out, rows.join("\n") + "\n");

    let mut reader = WindowReader::new([&file, &file], 200, 239).into_buf_read();
    let mut row = String::new();
    std::io::BufRead::read_line(&mut reader, &mut row).unwrap();
    assert_eq!(row.trim_end(), rows[0]);
    drop(reader);
}

fn empty_block(height: u64) -> String {
    format!(r#"{{"block_number":{height},"block_time":"2026-12-16T19:16:30.966","events":[]}}"#)
}

#[test]
fn check_bounds_damaged_rewind_excludes_observed_span() {
    let dir = Dir::new("damaged-rewind");
    dir.hour("raw_book_diffs", 8, &[empty_block(100)]);
    dir.hour(
        "raw_book_diffs",
        9,
        &[
            empty_block(101),
            "{".into(),
            empty_block(102),
            empty_block(103),
            empty_block(101),
        ],
    );
    dir.hour("raw_book_diffs", 10, &[empty_block(104)]);
    dir.hour(
        "fills",
        9,
        &(100..=104).map(empty_block).collect::<Vec<_>>(),
    );
    let report = dir.check();
    let file = &stream(&report, Stream::Diffs).files[1];
    assert_eq!((file.first_block, file.last_block), (Some(101), Some(101)));
    assert_eq!(file.malformed, 1);
    assert_eq!(
        report
            .usable
            .iter()
            .map(|r| (r.from, r.to))
            .collect::<Vec<_>>(),
        [(100, 100), (104, 104)]
    );
}

#[test]
fn check_bounds_maximum_conflict_is_not_usable() {
    let dir = Dir::new("max-conflict");
    let last = empty_block(u64::MAX);
    dir.hour(
        "raw_book_diffs",
        9,
        &[last.clone(), last.replace(".966", ".967")],
    );
    dir.hour("fills", 9, &[last]);
    let report = dir.check();
    assert_eq!(stream(&report, Stream::Diffs).conflict_count, 1);
    assert_eq!(report.usable, []);
}

#[test]
fn check_bounds_mismatch_spanning_zero_to_maximum() {
    let dir = Dir::new("max-gap");
    dir.hour(
        "raw_book_diffs",
        9,
        &[empty_block(0), empty_block(u64::MAX)],
    );
    dir.hour(
        "fills",
        9,
        &[
            empty_block(0),
            empty_block(u64::MAX - 1),
            empty_block(u64::MAX),
        ],
    );
    let report = dir.check();
    assert_eq!(report.mismatch_count, 1);
    let gap = report.mismatches[0].range;
    assert_eq!((gap.from, gap.to), (u64::MAX - 1, u64::MAX - 1));
    assert_eq!(stream(&report, Stream::Diffs).missing_blocks, u64::MAX - 1);
}

#[test]
fn check_bounds_disjoint_streams_have_no_common_span() {
    let dir = Dir::new("disjoint");
    dir.hour("raw_book_diffs", 9, &[empty_block(0), empty_block(1)]);
    dir.hour("fills", 9, &[empty_block(4), empty_block(5)]);
    let report = dir.check();
    assert_eq!(report.usable, []);
    assert_eq!(report.mismatch_count, 0);
}

#[test]
fn check_bounds_maximum_checkpoint_is_not_a_seed() {
    let dir = Dir::new("max-checkpoint");
    std::fs::write(dir.0.join(format!("l4_checkpoint_{}.json", u64::MAX)), "").unwrap();
    dir.hour("raw_book_diffs", 9, &[empty_block(0)]);
    dir.hour("fills", 9, &[empty_block(0)]);
    assert!(dir.check().windows.is_empty());
}

#[test]
fn check_bounds_repeated_wide_gaps_do_not_wrap() {
    let dir = Dir::new("max-wide");
    dir.hour(
        "raw_book_diffs",
        9,
        &[
            empty_block(0),
            empty_block(u64::MAX - 1),
            empty_block(0),
            empty_block(u64::MAX - 1),
        ],
    );
    let report = dir.check();
    assert_eq!(
        stream(&report, Stream::Diffs).files[0].missing_inside,
        u64::MAX
    );
}

#[test]
fn check_bounds_inclusive_length_caps_only_the_full_domain() {
    use hyperghost::check::Range;

    let max = u64::MAX;
    assert_eq!(Range { from: 0, to: 0 }.len(), 1);
    assert_eq!(Range { from: max, to: max }.len(), 1);
    assert_eq!(
        Range {
            from: 0,
            to: max - 2
        }
        .len(),
        max - 1
    );
    assert_eq!(Range { from: 1, to: max }.len(), max);
    assert_eq!(Range { from: 0, to: max }.len(), max);
}

#[test]
fn check_bounds_gzip_error_keeps_last_complete_conflicting_block() {
    use std::io::Write;

    let dir = Dir::new("gzip-lookahead");
    for h in [101, 103] {
        std::fs::write(dir.0.join(format!("l4_checkpoint_{h:06}.json")), "").unwrap();
    }
    let clean = (101..=103).map(empty_block).collect::<Vec<_>>();
    let head = dir.hour("raw_book_diffs", 9, &clean);
    dir.hour("fills", 9, &clean);
    assert_eq!(dir.check().windows.len(), 1);

    // A complete conflicting copy just before an unreadable next member.
    let path = head.with_file_name("10.gz");
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    writeln!(encoder, "{}", clean[0]).unwrap();
    writeln!(encoder, "{}", clean[2].replace(".966", ".967")).unwrap();
    let mut bytes = encoder.finish().unwrap();
    bytes.extend_from_slice(b"not another gzip member");
    std::fs::write(&path, bytes).unwrap();

    let report = dir.check();
    let diffs = stream(&report, Stream::Diffs);
    let damaged = &diffs.files[1];
    assert!(damaged.error.is_some());
    assert!(!damaged.truncated_tail);
    assert_eq!(diffs.conflicts, [103], "{}", report.to_text());
    assert_eq!(damaged.last_block, Some(103));
    assert_eq!(report.usable, []);
    assert!(report.windows.is_empty());
}

#[test]
fn unreadable_or_malformed_hours_block_even_disjoint_windows() {
    let dir = Dir::new("bad-outside");
    for h in [100, 103] {
        std::fs::write(dir.0.join(format!("l4_checkpoint_{h:06}.json")), "").unwrap();
    }
    let clean = (101..=103).map(empty_block).collect::<Vec<_>>();
    let head = dir.hour("raw_book_diffs", 9, &clean);
    dir.hour("fills", 9, &clean);
    let baseline = dir.check();
    assert_eq!(baseline.windows.len(), 1);
    let broken = head.with_file_name("10.gz");
    std::fs::write(&broken, b"invalid gzip header").unwrap();
    for path in [broken.clone(), head.with_file_name("11")] {
        if path != broken {
            std::fs::remove_file(&broken).unwrap();
            dir.hour(
                "raw_book_diffs",
                11,
                &[empty_block(201), "{".into(), empty_block(202)],
            );
        }
        let report = dir.check();
        assert_eq!(report.usable, baseline.usable);
        assert!(report.windows.is_empty(), "{}", report.to_text());
        assert_eq!(report.unverifiable_blocks, 3);
        assert!(report.notes.iter().any(|note| note.contains("all hours")));
        let mut output = Vec::new();
        assert!(
            WindowReader::new([&head, &path], 101, 103)
                .read_to_end(&mut output)
                .is_err()
        );
    }
}

/// Audit finding N2 (2026-12-21): a conflicting copy in the second frame
/// of a multi-frame `.zst` hour (as `pzstd` or `cat a.zst b.zst` writes)
/// used to be ignored, since only the first frame was read: `check` said
/// clean and the window loaded. Both now see it.
#[test]
fn a_conflict_in_a_later_zst_frame_is_reported() {
    let dir = Dir::new("zst-frames");
    for h in [100, 103] {
        std::fs::write(dir.0.join(format!("l4_checkpoint_{h:06}.json")), "").unwrap();
    }
    let clean = (101..=103).map(empty_block).collect::<Vec<_>>();
    dir.hour("fills", 9, &clean);
    let hour = dir.hour("raw_book_diffs", 9, &clean);
    std::fs::remove_file(&hour).unwrap();
    let zst = hour.with_file_name("9.zst");
    for conflicting in [false, true] {
        let copy = if conflicting {
            empty_block(102).replace(".966", ".967")
        } else {
            empty_block(102)
        };
        let lines = [clean.clone(), vec![copy]].concat();
        std::fs::write(
            &zst,
            frames::frames_of_lines(&lines, &[3], frames::Check::Good),
        )
        .unwrap();
        let report = dir.check();
        let diffs = stream(&report, Stream::Diffs);
        assert_eq!(diffs.files[0].lines, 4, "{}", report.to_text());
        let mut out = String::new();
        let read = WindowReader::new([&zst], 101, 103).read_to_string(&mut out);
        if conflicting {
            assert_eq!(diffs.conflicts, [102], "{}", report.to_text());
            assert!(report.windows.is_empty());
            let e = read.unwrap_err().to_string();
            assert!(e.contains("two different copies"), "{e}");
        } else {
            assert_eq!(diffs.conflicts, Vec::<u64>::new());
            assert_eq!(report.windows.len(), 1, "{}", report.to_text());
            read.unwrap();
            assert_eq!(out.lines().count(), 3);
        }
    }
}

/// A damaged `.zst` frame (here its checksum) marks the hour unreadable in
/// `check`, as a damaged `.gz` does.
#[test]
fn a_zst_hour_failing_its_checksum_is_an_error_in_check() {
    let dir = Dir::new("zst-checksum");
    for h in [100, 103] {
        std::fs::write(dir.0.join(format!("l4_checkpoint_{h:06}.json")), "").unwrap();
    }
    let clean = (101..=103).map(empty_block).collect::<Vec<_>>();
    dir.hour("fills", 9, &clean);
    let hour = dir.hour("raw_book_diffs", 9, &clean);
    std::fs::remove_file(&hour).unwrap();
    let zst = hour.with_file_name("9.zst");
    std::fs::write(
        &zst,
        frames::frames_of_lines(&clean, &[], frames::Check::Bad),
    )
    .unwrap();
    let report = dir.check();
    let file = &stream(&report, Stream::Diffs).files[0];
    let e = file.error.as_deref().unwrap_or_default();
    assert!(e.contains("checksum"), "{}", report.to_text());
    assert!(report.windows.is_empty());
}

/// Review finding R1 (2026-12-21): a malformed last line counted as a
/// cut-off tail in any file, so a bad record ending a `.zst` hour was
/// dropped without a word. Only a plain file's unterminated last line can
/// be one (the node is writing it); with its newline, or in a `.gz` or
/// `.zst` hour, it is malformed: `check` marks the file and `WindowReader`
/// fails.
#[test]
fn only_a_plain_files_unterminated_last_line_is_a_cut_off_tail() {
    use std::io::Write;
    let dir = Dir::new("tails");
    for h in [100, 103] {
        std::fs::write(dir.0.join(format!("l4_checkpoint_{h:06}.json")), "").unwrap();
    }
    let clean = (101..=103).map(empty_block).collect::<Vec<_>>();
    dir.hour("fills", 9, &clean);
    let plain = dir.hour("raw_book_diffs", 9, &clean);
    std::fs::remove_file(&plain).unwrap();
    for (name, terminated, tail) in [
        ("9", false, true),
        ("9", true, false),
        ("9.gz", false, false),
        ("9.gz", true, false),
        ("9.zst", false, false),
        ("9.zst", true, false),
    ] {
        let mut body = clean.join("\n") + "\n" + r#"{"block_number":10"#;
        if terminated {
            body.push('\n');
        }
        let p = plain.with_file_name(name);
        let ext = Path::new(name).extension().and_then(|e| e.to_str());
        let bytes = if ext == Some("gz") {
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            e.write_all(body.as_bytes()).unwrap();
            e.finish().unwrap()
        } else if ext == Some("zst") {
            frames::frame(body.as_bytes(), frames::Check::Good)
        } else {
            body.into_bytes()
        };
        std::fs::write(&p, bytes).unwrap();
        let r = dir.check();
        let file = &stream(&r, Stream::Diffs).files[0];
        let case = format!("{name} terminated={terminated}\n{}", r.to_text());
        assert_eq!(file.truncated_tail, tail, "{case}");
        assert_eq!(file.malformed, usize::from(!tail), "{case}");
        assert_eq!(r.windows.len(), usize::from(tail), "{case}");
        let mut out = String::new();
        let read = WindowReader::new([&p], 101, 103).read_to_string(&mut out);
        if tail {
            read.unwrap();
            assert_eq!(out.lines().count(), 3);
        } else {
            let e = read.unwrap_err().to_string();
            assert!(e.contains("line 4"), "{name} {terminated}: {e}");
        }
        std::fs::remove_file(p).unwrap();
    }
}
