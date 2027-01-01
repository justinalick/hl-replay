//! A final complete JSON row need not end with a newline.
use hyperghost::Scale;
use hyperghost::node::{NodeReader, open_many};
use std::io::{Read, Write};

#[test]
fn consecutive_hours_do_not_join_adjacent_json_records() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("first.gz");
    let empty = dir.path().join("empty");
    let b = dir.path().join("second");
    let row =
        |h| format!(r#"{{"block_number":{h},"block_time":"2026-12-16T00:00:00","events":[]}}"#);
    std::fs::write(&empty, "").unwrap();
    std::fs::write(&b, row(101)).unwrap();
    for end in ["\n", "\r\n", ""] {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        write!(gz, "{}{end}", row(100)).unwrap();
        std::fs::write(&a, gz.finish().unwrap()).unwrap();
        let open = || open_many(&[&a, &empty, &b]).unwrap();
        let mut reader = open();
        let mut raw = String::new();
        reader.read_to_string(&mut raw).unwrap();
        assert_eq!(raw.lines().collect::<Vec<_>>(), [row(100), row(101)]);
        let data = NodeReader::new("SOL", Scale::perp(2))
            .read(open(), open())
            .unwrap();
        assert_eq!(data.blocks, Some((100, 101)));
    }
}
