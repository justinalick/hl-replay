//! Refuse mixed directory and explicit file inputs.
use std::process::Command;

#[test]
fn no_silent_fallback_from_explicit_files_to_a_directory() {
    for flag in ["--fills", "--statuses", "--checkpoint", "--diffs"] {
        let out = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
            .args([
                "own-orders",
                "tests/fixtures/node_hip3",
                "--market",
                "xyz:GOLD=4",
                "--user",
                "0x0000000000000000000000000000000000000001",
                flag,
                "missing",
            ])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{flag}");
        assert_eq!(out.stdout, b"");
        assert!(String::from_utf8_lossy(&out.stderr).contains("directory or explicit files"));
    }
}
