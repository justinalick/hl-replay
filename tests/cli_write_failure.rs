//! Report failed writes as I/O errors.
#[cfg(target_os = "linux")]
#[test]
fn failed_report_output_returns_an_io_error() {
    for args in [
        &[
            "cost", "--demo", "SOL", "--side", "buy", "--size", "1", "--json",
        ][..],
        &["matching", "--help"],
    ] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_hyperghost"))
            .args(args)
            .stdout(
                std::fs::OpenOptions::new()
                    .write(true)
                    .open("/dev/full")
                    .unwrap(),
            )
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("stdout"));
        assert!(!String::from_utf8_lossy(&out.stderr).contains("panicked"));
    }
}
