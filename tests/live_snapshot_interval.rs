//! Snapshot retention runs even for a view fed only by local checkpoints.

use hyperghost::Scale;
use hyperghost::live::{Health, Live, LiveConfig};
use std::fs;
use std::time::{Duration, Instant};

#[test]
fn a_long_snapshot_interval_cannot_panic_verification() {
    let dir = tempfile::tempdir().unwrap();
    for stream in ["fills", "raw_book_diffs"] {
        let hour = dir
            .path()
            .join(format!("node_{stream}_by_block/hourly/20261201"));
        fs::create_dir_all(&hour).unwrap();
        fs::write(
            hour.join("1"),
            "{\"block_number\":123457,\"block_time\":\"2026-12-01T01:00:00\",\"events\":[]}\n",
        )
        .unwrap();
    }
    let ck = dir.path().join("ck");
    fs::create_dir(&ck).unwrap();
    let book = r#"[["SOL",[[],[]]]]"#;
    fs::write(ck.join("123456.json"), book).unwrap();
    let mut cfg = LiveConfig::new(dir.path(), &ck, &[("SOL", Scale::perp(2))]);
    cfg.watch = false;
    cfg.snapshot_every = Duration::MAX;
    let mut live = Live::open(cfg).unwrap();
    let start = Instant::now();
    for height in [123_456, 123_457] {
        while live.health() != &(Health::Serving { verified: height }) {
            assert!(start.elapsed() < Duration::from_secs(20));
            live.poll().unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        if height == 123_456 {
            fs::write(ck.join("123457.json"), book).unwrap();
        }
    }
}
