//! A report write failure must follow the documented I/O exit path.
#[cfg(target_os = "linux")]
#[test]
fn check_stdout_failure() {
    for flags in [
        vec![],
        vec!["--json"],
        vec!["--clocks"],
        vec!["--json", "--clocks"],
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("node_raw_book_diffs"), "bad json\n").unwrap();
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_hyperghost"));
        cmd.arg("check").arg(dir.path()).args(flags);
        let ok = cmd.output().unwrap();
        assert_eq!(ok.status.code(), Some(1));
        assert_ne!(ok.stdout.len(), 0);
        let full = cmd
            .stdout(std::fs::File::create("/dev/full").unwrap())
            .output()
            .unwrap();
        let message = String::from_utf8_lossy(&full.stderr);
        assert_eq!(full.status.code(), Some(2), "{message}");
        assert!(message.contains("writing stdout"), "{message}");
        assert!(!message.contains("panicked"));
    }
}
