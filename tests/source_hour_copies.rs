//! During compression the original hour and its archive can both be present.
use flate2::{Compression, write::GzEncoder};
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Market, NodeDir, NodeFiles, Source, Window};
use std::fs;
use std::io::Write;
use std::path::Path;

fn gzip(path: &Path, data: &str) {
    let mut writer = GzEncoder::new(fs::File::create(path).unwrap(), Compression::fast());
    writer.write_all(data.as_bytes()).unwrap();
    writer.finish().unwrap();
}

fn line(h: u64) -> String {
    format!("{{\"block_time\":\"2026-12-16T00:00:01.5\",\"block_number\":{h},\"events\":[]}}\n")
}

#[test]
fn compression_copies_do_not_displace_the_previous_or_next_hour() {
    let root = tempfile::tempdir().unwrap();
    let cks = root.path().join("checkpoints");
    let diffs = root
        .path()
        .join("node_raw_book_diffs_by_block/hourly/20261216");
    let fills = root.path().join("node_fills_by_block/hourly/20261216");
    for p in [&cks, &diffs, &fills] {
        fs::create_dir_all(p).unwrap();
    }
    let books = r#"[["SOL",[[],[]]],["BTC",[[],[]]]]"#;
    fs::write(cks.join("123456.json"), books).unwrap();
    gzip(&cks.join("123456.json.gz"), books);
    gzip(&cks.join("123458.json.gz"), books);
    let dir = NodeDir::new(root.path(), &cks);
    let markets = [
        Market::perp("SOL", 2),
        Market::perp("BTC", 5),
        Market::perp("SOL", 2),
    ];
    let w = Window {
        from_block: Some(123_457),
        to_block: Some(123_458),
    };
    let window = line(123_457) + &line(123_458);
    fs::write(fills.join("9"), &window).unwrap();
    fs::write(diffs.join("9"), &window).unwrap();
    gzip(&diffs.join("9.gz"), &window);
    fs::write(diffs.join("10"), line(123_459)).unwrap();
    let paths = ["8", "9", "9.gz", "10", "10.gz"].map(|s| diffs.join(s));
    for conflict in [None, Some(8), Some(10)] {
        let repeated = |hour| {
            if conflict == Some(hour) {
                line(123_457).replace(".5", ".6")
            } else {
                line(123_457)
            }
        };
        fs::write(&paths[0], line(123_456) + &repeated(8)).unwrap();
        gzip(&paths[4], &(line(123_459) + &repeated(10)));
        let explicit = NodeFiles {
            diffs: paths.to_vec(),
            ..dir.files(w).unwrap()
        };
        for source in [&explicit as &dyn Source, &dir] {
            let result = source.load_many(&markets, w);
            if conflict.is_some() {
                let err = result.unwrap_err().to_string();
                assert!(
                    err.contains("block 123457 has two different copies"),
                    "{err}"
                );
            } else {
                let loaded = result.unwrap();
                assert_eq!(loaded.len(), 3);
                for market in loaded {
                    market.verify(ReplayConfig::default()).unwrap();
                }
            }
        }
    }
}
