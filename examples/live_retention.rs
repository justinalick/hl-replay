//! Time one serving poll per node write with retained hourly files.
//! `cargo run --release --example live_retention -- 90 100`
//! Arguments are prior days (24 files each per stream) and measured blocks.
//! Writer pacing, checkpoint startup and file creation are outside the timer.
use hyperghost::Scale;
use hyperghost::live::{Health, Live, LiveConfig};
use std::fs::{self, File};
use std::io::{BufRead, Write};
use std::path::Path;
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let days: usize = args.next().map_or(30, |v| v.parse().unwrap());
    let blocks: usize = args.next().map_or(100, |v| v.parse().unwrap());
    assert!((1..10_000).contains(&blocks));
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/node");
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let ck = root.join("ck");
    fs::create_dir(&ck).unwrap();
    let seed = "sol_1260150000_l4_checkpoint.json.gz";
    fs::copy(fixture.join(seed), ck.join(seed)).unwrap();
    let mut streams = ["raw_book_diffs", "fills"].map(|name| {
        let hourly = root.join(format!("node_{name}_by_block/hourly"));
        let day = hourly.join("20261216");
        fs::create_dir_all(&day).unwrap();
        let mut file = File::create(day.join("19")).unwrap();
        let input = fixture.join(format!("sol_1260150001_1260160000_node_{name}.jsonl.gz"));
        let mut lines = hyperghost::node::open(input).unwrap().lines();
        writeln!(file, "{}", lines.next().unwrap().unwrap()).unwrap();
        (hourly, file, lines)
    });
    let mut cfg = LiveConfig::new(root, &ck, &[("SOL", Scale::perp(2))]);
    cfg.watch = false;
    let mut live = Live::open(cfg).unwrap();
    let start = Instant::now();
    loop {
        let (_, block) = live.poll_block().unwrap();
        if let Some(b) = block {
            assert_eq!(b.height, 1_260_150_001);
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(2));
    }
    // Add historical placeholders after seeding so only EOF discovery sees them.
    for (hourly, _, _) in &streams {
        for i in 0..days {
            let dir = hourly.join(format!("{i:08}"));
            fs::create_dir(&dir).unwrap();
            for h in 0..24 {
                File::create(dir.join(h.to_string())).unwrap();
            }
        }
    }
    let mut samples = Vec::with_capacity(blocks);
    let mut fills = 0;
    for i in 0..blocks {
        std::thread::sleep(Duration::from_millis(65));
        for (_, file, lines) in &mut streams {
            writeln!(file, "{}", lines.next().unwrap().unwrap()).unwrap();
        }
        let t = Instant::now();
        let (_, block) = live.poll_block().unwrap();
        samples.push(t.elapsed());
        let b = block.unwrap();
        assert_eq!(b.height, 1_260_150_002 + i as u64);
        fills += b.markets[0].executions().count();
    }
    assert!(matches!(live.health(), Health::Serving { .. }));
    samples.sort_unstable();
    println!(
        "{days} prior days, {blocks} blocks, {} events including seed block, {fills} measured fills, p50 {:?}, p95 {:?}",
        live.stats().events,
        samples[blocks / 2],
        samples[blocks * 95 / 100]
    );
}
