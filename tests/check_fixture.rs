//! M27: `hl-replay check` on the committed node fixture, and on copies of
//! it with injected gaps, rewinds, conflicting copies and cut-off lines,
//! laid out as a node writes them (`node_*_by_block/hourly/{date}/{hour}`).

#![allow(clippy::many_single_char_names)]

use std::io::Read;
use std::path::{Path, PathBuf};

use hl_replay::Scale;
use hl_replay::check::{CheckReport, Stream, WindowReader, check};
use hl_replay::node::{NodeReader, read_checkpoint_file, verified_replay};
use hl_replay::replay::ReplayConfig;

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
        let p = std::env::temp_dir().join(format!("hl-replay-check-{name}-{}", std::process::id()));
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

fn stream(r: &CheckReport, s: Stream) -> &hl_replay::check::StreamReport {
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
    let e = WindowReader::new([&dp], SEED + 1, END)
        .read_to_string(&mut s)
        .unwrap_err();
    assert!(e.to_string().contains("not in the files"), "{e}");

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
    dir.hour("raw_book_diffs", 19, &dd);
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
    assert!(check(Path::new("/nonexistent/hl-replay")).is_err());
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
    use hl_replay::check::Range;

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
