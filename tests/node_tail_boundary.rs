//! A newline finishes a node writer's record even after the requested end.
use hyperghost::{Scale, node::NodeReader};

#[test]
fn raw_reader_only_skips_an_unterminated_tail() {
    let reader = NodeReader::new("SOL", Scale::perp(2)).blocks(Some(101), Some(101));
    let row = r#"{"local_time":"a","block_time":"2026-12-16T19:00:00.03","block_number":101,"events":[]}"#;
    let partial = format!("{row}\n{{\"block_number\":102,");
    for stream in ["diffs", "fills"] {
        let read = |tail: &str| {
            let (d, f) = if stream == "diffs" {
                (tail, row)
            } else {
                (row, tail)
            };
            reader.read(d.as_bytes(), f.as_bytes())
        };
        assert_eq!(read(&partial).unwrap().blocks, Some((101, 101)));
        for end in ["\n", "\r\n"] {
            let err = read(&format!("{partial}{end}")).unwrap_err();
            assert!(err.to_string().contains(stream), "{err}");
        }
        assert!(read(&format!("{row}\n{row}")).is_err());
    }
}
