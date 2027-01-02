//! Deep restarts can put an earlier copy before a bisection midpoint.
use hyperghost::Scale;
use hyperghost::live::{Health, Live, LiveConfig};
use std::fs;
use std::time::{Duration, Instant};

fn startup(across: bool, changed: bool) {
    let root = tempfile::tempdir().unwrap();
    let ck = root.path().join("ck");
    fs::create_dir(&ck).unwrap();
    fs::write(ck.join("123456.json"), r#"[["SOL",[[],[]]]]"#).unwrap();
    let record = |height, second| {
        format!(
            "{{\"block_number\":{height},\"block_time\":\"2027-01-01T09:59:{second}\",\"events\":[]}}\n"
        )
    };
    let mut first = record(123_456, 56) + &record(123_457, 57);
    // The restart catches up from older history. At every midpoint
    // sampled by a binary search, the block precedes the checkpoint.
    for height in 93_456..=123_456 {
        first.push_str(&record(height, 56));
    }
    let second = record(123_457, if changed { 58 } else { 57 }) + &record(123_458, 59);
    for stream in ["fills", "raw_book_diffs"] {
        let day = root
            .path()
            .join(format!("node_{stream}_by_block/hourly/20270101"));
        fs::create_dir_all(&day).unwrap();
        if across {
            fs::write(day.join("9"), &first).unwrap();
            fs::write(day.join("10"), &second).unwrap();
        } else {
            fs::write(day.join("10"), first.clone() + &second).unwrap();
        }
    }
    let mut cfg = LiveConfig::new(root.path(), &ck, &[("SOL", Scale::perp(2))]);
    cfg.watch = false;
    let mut live = Live::open(cfg).unwrap();
    let start = Instant::now();
    loop {
        live.poll().unwrap();
        assert!(start.elapsed() < Duration::from_secs(10));
        if live.head().is_some_and(|h| h.0 == 123_458) && (changed || live.book("SOL").is_some()) {
            break;
        }
    }
    if changed {
        assert!(matches!(
            live.health(),
            Health::Resyncing { need: 123_457, .. }
        ));
    } else {
        assert_eq!(live.health(), &Health::Serving { verified: 123_456 });
    }
    for (_, counts) in live.stream_counts() {
        assert_eq!(counts.duplicates, 1);
        assert_eq!(counts.received, 2);
    }
}

#[test]
fn deep_restart_in_the_previous_hour() {
    for changed in [true, false] {
        startup(true, changed);
    }
}

#[test]
fn deep_restart_inside_the_selected_hour() {
    for changed in [true, false] {
        startup(false, changed);
    }
}
