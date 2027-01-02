//! Only an unfinished plain writer can leave a partial record on rollover.
use flate2::{Compression, write::GzEncoder};
use hyperghost::Scale;
use hyperghost::live::{Health, Live, LiveConfig, Note};
use std::fs;
use std::io::Write as _;
use std::time::{Duration, Instant};

fn rollover(compressed: bool, tail: &str) -> (Health, Vec<Note>) {
    let root = tempfile::tempdir().unwrap();
    let hour = |stream: &str| {
        root.path()
            .join(format!("node_{stream}_by_block/hourly/20261201"))
    };
    let row = |b: u64| {
        format!("{{\"block_number\":{b},\"block_time\":\"2026-12-01T01:00:00\",\"events\":[]}}")
    };
    for stream in ["raw_book_diffs", "fills"] {
        fs::create_dir_all(hour(stream)).unwrap();
        fs::write(hour(stream).join("1"), row(123_457) + "\n").unwrap();
    }
    let ck = root.path().join("ck");
    fs::create_dir(&ck).unwrap();
    fs::write(ck.join("123456.json"), r#"[["SOL",[[],[]]]]"#).unwrap();
    let mut cfg = LiveConfig::new(root.path(), &ck, &[("SOL", Scale::perp(2))]);
    cfg.watch = false;
    let mut live = Live::open(cfg).unwrap();
    let start = Instant::now();
    while live.book("SOL").is_none() {
        assert!(start.elapsed() < Duration::from_secs(20));
        live.poll().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    let bytes = row(123_458) + tail;
    let diffs = hour("raw_book_diffs");
    if compressed {
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(bytes.as_bytes()).unwrap();
        fs::write(diffs.join("2.gz"), gz.finish().unwrap()).unwrap();
    } else {
        fs::write(diffs.join("2"), bytes).unwrap();
    }
    fs::write(diffs.join("3"), row(123_459) + "\n").unwrap();
    fs::write(
        hour("fills").join("2"),
        row(123_458) + "\n" + &row(123_459) + "\n",
    )
    .unwrap();
    let mut notes = Vec::new();
    while live.head().unwrap().0 < 123_459 {
        assert!(start.elapsed() < Duration::from_secs(20));
        notes.extend(live.poll().unwrap().notes);
        std::thread::sleep(Duration::from_millis(1));
    }
    (live.health().clone(), notes)
}

#[test]
fn bad_compressed_tail_stops_serving_with_or_without_newline() {
    for tail in ["\n{\n", "\n{"] {
        let (health, notes) = rollover(true, tail);
        assert!(
            matches!(health, Health::Resyncing { need: 123_459, .. }),
            "{health:?} {notes:?}"
        );
        assert!(
            notes
                .iter()
                .any(|n| matches!(n, Note::Stopped {reason} if reason.contains("malformed line")))
        );
        assert!(!notes.iter().any(|n| matches!(n, Note::Truncated { .. })));
    }
}

#[test]
fn plain_cut_and_complete_unterminated_archive_remain_usable() {
    for (compressed, tail) in [(false, "\n{"), (true, ""), (true, "\n  ")] {
        let (health, notes) = rollover(compressed, tail);
        assert!(
            matches!(health, Health::Serving { .. }),
            "{health:?} {notes:?}"
        );
        assert_eq!(
            notes.iter().any(|n| matches!(n, Note::Truncated { .. })),
            !compressed
        );
    }
}
