//! Live mode latency on a fake node: `live::demo::Demo` plays the SOL node
//! fixture at its recorded block pace (about 14 blocks a second), each line
//! stamped with the time it is written, as the node stamps `local_time`,
//! while `Live` follows it. Prints node write to book updated, and decode
//! plus apply per block, as `hyperghost live --for` does.
//!
//! ```text
//! cargo run --release --example live_latency -- [--blocks 3000] [--poll]
//! ```
//!
//! `--poll` turns the directory watch off (`LiveConfig::watch`) and polls
//! every 2 ms instead, as 0.5.2 did.

use std::path::Path;
use std::time::{Duration, Instant};

use hyperghost::Scale;
use hyperghost::live::demo::Demo;
use hyperghost::live::{Live, Stats};

#[allow(clippy::cast_precision_loss)] // durations far below 2^52 ns
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let blocks: u64 = args
        .iter()
        .position(|a| a == "--blocks")
        .and_then(|i| args.get(i + 1))
        .map_or(3_000, |v| v.parse().expect("--blocks needs a number"));
    let poll = args.iter().any(|a| a == "--poll");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/node");
    let demo = Demo::start(&fixture, 1.0).expect("demo");
    let (first, last) = demo.blocks();
    let stop_at = last.min(first + blocks);
    let mut cfg = demo.config(&[("SOL", Scale::perp(2))]);
    cfg.watch = !poll;
    let mut live = Live::open(cfg).expect("open");
    if let Some(e) = live.watch_error() {
        eprintln!("watch failed, polling: {e}");
    }
    let deadline = Instant::now() + Duration::from_secs(blocks / 5 + 60);
    live.run(Some(deadline), |l, _| {
        l.head().is_none_or(|h| h.0 < stop_at)
    })
    .expect("run");
    assert_eq!(
        live.head().map(|h| h.0),
        Some(stop_at),
        "{:?}",
        live.health()
    );
    let s = live.stats();
    let q = |v: &[u64], p: f64| Stats::quantile(v, p).map_or(f64::NAN, |x| x as f64 / 1e3);
    println!(
        "{} blocks at the recorded pace, {}: write to book p50 {:.0} us, p99 {:.0} us \
         ({} samples); decode + apply p50 {:.0} us, p99 {:.0} us",
        stop_at - first,
        if live.watching() {
            "watching"
        } else {
            "polling every 2 ms"
        },
        q(&s.latency_ns, 0.5),
        q(&s.latency_ns, 0.99),
        s.latency_ns.len(),
        q(&s.cost_ns, 0.5),
        q(&s.cost_ns, 0.99),
    );
}
