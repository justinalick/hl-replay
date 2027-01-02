//! A checker window must be readable in physical order across the supplied hours.
use hyperghost::check::{WindowReader, check};
use std::{fs, io::Read};

fn hours(first: &[u64], second: &[u64], checkpoints: &[u64]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for h in checkpoints {
        fs::write(dir.path().join(format!("l4_checkpoint_{h:06}.json")), "[]").unwrap();
    }
    for kind in ["raw_book_diffs", "fills"] {
        let day = dir
            .path()
            .join(format!("node_{kind}_by_block/hourly/20261216"));
        fs::create_dir_all(&day).unwrap();
        let rows = |blocks: &[u64]| {
            blocks
                .iter()
                .map(|b| format!(r#"{{"block_time":"t","block_number":{b},"events":[]}}"#))
                .collect::<Vec<_>>()
                .join("\n")
        };
        if kind == "fills" {
            let end = *checkpoints.last().unwrap();
            fs::write(day.join("9"), rows(&(101..=end).collect::<Vec<_>>())).unwrap();
        } else {
            fs::write(day.join("9"), rows(first)).unwrap();
            fs::write(day.join("10"), rows(second)).unwrap();
        }
    }
    dir
}

#[test]
fn late_predecessor_requires_a_later_copy_of_its_successor() {
    for (tail, ok) in [(&[102][..], false), (&[102, 103], true)] {
        let dir = hours(&[101, 103], tail, &[100, 103]);
        let files = [9, 10].map(|h| {
            dir.path()
                .join(format!("node_raw_book_diffs_by_block/hourly/20261216/{h}"))
        });
        assert_eq!(
            WindowReader::new(files, 101, 103)
                .read_to_end(&mut Vec::new())
                .is_ok(),
            ok
        );
        let report = check(dir.path()).unwrap();
        assert_eq!(report.usable[0].len(), 3);
        assert_eq!(
            report.windows.len(),
            usize::from(ok),
            "{}",
            report.to_text()
        );
        assert_eq!(report.unverifiable_blocks, if ok { 0 } else { 3 });
        assert_eq!(report.problems == 0, ok);
    }
}

#[test]
fn checkpoints_can_restart_the_read_on_both_sides_of_a_reversal() {
    let dir = hours(&[101, 103, 104], &[102], &[100, 102, 104]);
    let report = check(dir.path()).unwrap();
    assert_eq!(
        report
            .windows
            .iter()
            .map(|w| (w.from, w.to))
            .collect::<Vec<_>>(),
        [(101, 102), (103, 104)]
    );
    assert_eq!(report.unverifiable_blocks, 0);
}

#[test]
fn a_later_seed_can_reach_a_window_the_first_seed_cannot() {
    let dir = hours(&[102, 103, 104], &[101], &[100, 101, 104]);
    let report = check(dir.path()).unwrap();
    assert_eq!(report.windows.len(), 2);
    assert_eq!(report.windows[0].verify_at, [101]);
    assert_eq!(report.windows[1].verify_at, [104]);
    assert_eq!(report.unverifiable_blocks, 0);
}

#[test]
fn failed_interval_does_not_hide_a_later_valid_window() {
    let dir = hours(&[102, 103, 104], &[101], &[100, 102, 104]);
    let report = check(dir.path()).unwrap();
    assert_eq!(report.windows.len(), 1);
    assert_eq!(report.windows[0].checkpoint, 102);
    assert_eq!(report.windows[0].verify_at, [104]);
    assert_eq!(report.unverifiable_blocks, 2);
    assert!(report.notes.iter().any(|n| n.contains("file order")));
}
