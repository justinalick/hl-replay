//! A shorter stream can reduce the replay window without relaxing tail checks.
use hyperghost::check::WindowReader;
use std::io::{ErrorKind, Read};

#[test]
fn shortened_scan_checks_tail_in_file_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hour");
    let scan = |heights: &[u64], to| {
        use std::fmt::Write as _;
        let mut raw = String::new();
        for b in heights {
            writeln!(
                raw,
                "{{\"block_number\":{b},\"block_time\":\"2026-01-01T00:00:00\",\"events\":[]}}"
            )
            .unwrap();
        }
        std::fs::write(&path, raw).unwrap();
        let mut reader = WindowReader::new([&path], 5, to).scan_to(7);
        let mut text = String::new();
        let result = reader.read_to_string(&mut text);
        (result.map_err(|e| e.kind()), reader.ran_out(), text)
    };
    for input in [&[5, 7, 6][..], &[7, 5, 6], &[5, 7, 6, 6]] {
        assert_eq!(scan(input, 7).0, Err(ErrorKind::InvalidData));
        let (result, short, text) = scan(input, 5);
        assert_eq!(result, Err(ErrorKind::InvalidData), "{input:?}");
        assert_eq!(short, None);
        assert_eq!(text, "");
    }
    let empty = dir.path().join("empty-hour");
    std::fs::write(&empty, "").unwrap();
    let mut reader = WindowReader::new([&path, &empty], 5, 5).scan_to(7);
    let err = reader.read_to_string(&mut String::new()).unwrap_err();
    assert!(err.to_string().contains("out of order"));
    assert!(!err.to_string().contains("empty-hour"));
    for input in [&[5][..], &[5, 6], &[5, 6, 7], &[5, 7, 6, 7], &[6, 5, 6, 7]] {
        let (result, _, text) = scan(input, 5);
        result.unwrap();
        assert_eq!(text.lines().count(), 1);
    }
}
