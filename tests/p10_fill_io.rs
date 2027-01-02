//! A failed listing must not leave half of the requested fill test.
#[cfg(target_os = "linux")]
#[test]
fn output_failure_leaves_a_complete_test() {
    use std::{fs, process::Command};
    let files = ["market.jsonl", "orders.jsonl", "answers.json"];
    let dir = tempfile::tempdir().unwrap();
    for failed in [false, true] {
        let out = dir.path().join(if failed { "failed" } else { "control" });
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_hyperghost"));
        cmd.args([
            "fill-test",
            "make",
            "tests/fixtures/node_hip3",
            "xyz:GOLD",
            "4",
        ])
        .arg(&out)
        .args(["--per-group", "1"]);
        if failed {
            cmd.stdout(fs::File::create("/dev/full").unwrap());
        }
        let result = cmd.output().unwrap();
        if failed {
            assert_eq!(result.status.code(), Some(2));
            assert!(String::from_utf8_lossy(&result.stderr).contains("writing stdout"));
        } else {
            assert!(result.status.success());
            assert_eq!(String::from_utf8(result.stdout).unwrap().lines().count(), 3);
        }
        for name in files {
            let contents = fs::read(out.join(name)).unwrap();
            assert!(!contents.is_empty());
            assert_eq!(
                contents,
                fs::read(dir.path().join("control").join(name)).unwrap()
            );
        }
    }
}
