//! Clock audits follow physical input order independently of coverage checks.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

struct Recording(PathBuf);

impl Recording {
    fn new(tag: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("hyperghost-clocks-{tag}-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn hour(&self, stream: &str, name: &str, body: &str) {
        let dir = self
            .0
            .join(format!("node_{stream}_by_block/hourly/20251201"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), body).unwrap();
    }

    fn audit(&self, exit: i32) -> Value {
        let original: Value = serde_json::from_str(&check(&self.0, &["--json"], exit)).unwrap();
        assert!(original.get("clocks").is_none());
        let mut report: Value =
            serde_json::from_str(&check(&self.0, &["--clocks", "--json"], exit)).unwrap();
        let clocks = report.as_object_mut().unwrap().remove("clocks").unwrap();
        assert_eq!(report, original);
        clocks
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn check(root: &Path, args: &[&str], exit: i32) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .arg("check")
        .args(args)
        .arg(root)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(exit), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn line(height: u64, time: &str) -> String {
    format!(
        "{}\n",
        json!({"block_number": height, "block_time": time, "events": []})
    )
}

const EPOCH: &str = "1970-01-01T00:00:00";
const LATER: &str = "1970-01-01T00:00:00.000000007";

#[test]
fn split_hour_clocks_supplement_coverage_without_changing_exit_status() {
    let dir = Recording::new("split");
    for name in ["checkpoint-000009", "checkpoint-000014"] {
        std::fs::write(dir.0.join(name), "").unwrap();
    }
    // Hours 9 and 10 must be compared in numeric order. The reversal is
    // across the file boundary, on the second physical line after a blank.
    dir.hour("raw_book_diffs", "9", &(line(10, LATER) + &line(11, LATER)));
    let tail = format!(
        "\n{}{}{}",
        line(12, EPOCH),
        line(13, "broken"),
        line(14, LATER)
    );
    dir.hour("raw_book_diffs", "10", &tail);
    let fills: String = (10..=14).map(|h| line(h, EPOCH)).collect();
    dir.hour("fills", "9", &fills);
    let clocks = dir.audit(0);
    assert_eq!(clocks.as_array().unwrap().len(), 2);
    let file: PathBuf = ["node_raw_book_diffs_by_block", "hourly", "20251201", "10"]
        .iter()
        .collect();
    assert_eq!(
        clocks[0],
        json!({
            "stream":"diffs", "valid":4, "invalid":1, "above_i64":0,
            "comparisons":2, "ties":1, "reversals":1, "height_breaks":0,
            "max_forward_ns":0, "max_backward_ns":7,
            "first_invalid":{"height":13, "previous_height":null, "file":file, "line":3},
            "first_reversal":{"height":12, "previous_height":11, "file":file, "line":2}
        })
    );
    assert_eq!(clocks[1]["stream"], "fills");
    assert_eq!(clocks[1]["ties"], 4);
    assert_eq!(clocks[1]["comparisons"], 4);
    assert_eq!(clocks[1]["first_reversal"], Value::Null);
    let plain = check(&dir.0, &[], 0);
    let extended = check(&dir.0, &["--clocks"], 0);
    let extra = extended.strip_prefix(&plain).unwrap();
    assert!(extra.contains("first reversal 11 -> 12"), "{extra}");
    assert!(extra.contains("first invalid time at block 13"), "{extra}");
}

#[test]
fn damaged_lines_tails_and_unreadable_hours_interrupt_adjacent_heights() {
    let dir = Recording::new("damaged");
    let head = line(10, LATER) + "{bad}\n" + &line(11, EPOCH) + "{";
    dir.hour("fills", "1", &head);
    dir.hour("fills", "2", &line(12, LATER));
    // A bad zstd header reliably fails even under elevated permissions.
    dir.hour("fills", "3.zst", "damaged");
    dir.hour("fills", "4", &(line(13, EPOCH) + &line(14, LATER)));
    let clocks = dir.audit(1);
    let audit = &clocks[0];
    assert_eq!(audit["valid"], 5);
    assert_eq!(audit["invalid"], 0);
    assert_eq!(audit["comparisons"], 1);
    assert_eq!(audit["reversals"], 0);
    assert_eq!(audit["max_forward_ns"], 7);
    assert_eq!(audit["height_breaks"], 0);
}

#[test]
fn repeated_spans_count_again_and_unsigned_time_is_not_clamped() {
    let dir = Recording::new("repeat");
    let span = line(10, EPOCH) + &line(11, "2554-07-21T23:34:33.709551615Z");
    dir.hour("fills", "1", &span);
    dir.hour("fills", "2", &(span + &line(13, EPOCH)));
    let clocks = dir.audit(1);
    let audit = &clocks[0];
    assert_eq!(audit["valid"], 5);
    assert_eq!(audit["above_i64"], 2);
    assert_eq!(audit["comparisons"], 2);
    assert_eq!(audit["height_breaks"], 2);
    assert_eq!(audit["reversals"], 0);
    assert_eq!(audit["max_forward_ns"], u64::MAX);
}

#[test]
fn missing_path_is_still_a_usage_error() {
    let dir = Recording::new("missing");
    assert_eq!(
        check(&dir.0.join("missing"), &["--clocks", "--json"], 2),
        ""
    );
}
