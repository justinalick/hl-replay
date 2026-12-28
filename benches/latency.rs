//! Per-update latency: times every book update of the input individually
//! and reports percentiles. Criterion reports batch means, not tails, so the
//! p50/p99 numbers come from here (DESIGN.md section 8).
//!
//! Each sample brackets one `Book::apply` with `Instant::now()`. The cost of
//! the timer pair itself is measured and reported so it can be subtracted.
//!
//! The input is the committed fixture, or the extract in the directory
//! named by `HYPERGHOST_DATA`, of the coin named by `HYPERGHOST_COIN` when
//! it is not BTC (see `docs/benchmarks.md`). The bench also prints how long
//! the input took from compressed files to verified events, loaded the way
//! the library loads it, how often the whole book's structure was checked
//! on the way (`HYPERGHOST_FULL_BOOK_CHECK=1` makes that every block), and
//! the memory it took.

use std::hint::black_box;
use std::time::Instant;

#[allow(missing_docs, dead_code)]
mod common;

/// Passes over the input: 20 for the fixture, fewer for a long input, so
/// that at least 20 million updates are timed where one pass has fewer.
fn passes(events: usize) -> usize {
    (20_000_000 / events.max(1)).clamp(1, 20)
}

fn pct(sorted: &[u64], p: f64) -> u64 {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let i = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[i]
}

/// Node data for `HYPERGHOST_NODE=1`: the public node fixture (10,000
/// blocks of SOL), or, with `HYPERGHOST_NODE_DIR` (a node data directory),
/// `HYPERGHOST_NODE_CHECKPOINTS`, `HYPERGHOST_NODE_COIN` and
/// `HYPERGHOST_NODE_SZ_DECIMALS`, every checkpoint interval of that
/// directory, verified, concatenated into one event stream.
fn node_input() -> (hyperghost::Book, Vec<hyperghost::Event>) {
    use hyperghost::node::{NodeReader, open, read_checkpoint_file, verified_replay};
    use hyperghost::source::{Loaded, Market, NodeDir, Source, Window};
    let t = Instant::now();
    if let Some(root) = std::env::var_os("HYPERGHOST_NODE_DIR") {
        let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} not set"));
        let dir = NodeDir::new(root, var("HYPERGHOST_NODE_CHECKPOINTS"));
        let m = Market::perp(
            &var("HYPERGHOST_NODE_COIN"),
            var("HYPERGHOST_NODE_SZ_DECIMALS").parse().unwrap(),
        );
        let loaded = dir.load(&m, Window::default()).unwrap();
        let Loaded::Node { data, checkpoints } = &loaded else {
            unreachable!()
        };
        let (window, report) = verified_replay(
            data,
            checkpoints,
            hyperghost::replay::ReplayConfig::default(),
        )
        .unwrap_or_else(|v| panic!("refusing to benchmark: {v}"));
        let seed = window.into_replay().book().clone();
        println!(
            "input: node directory, {} ({} events, {} checkpoints checked)",
            m.coin,
            data.events.len(),
            report.checkpoints_checked
        );
        println!(
            "from compressed files to verified events: {:.3} s",
            t.elapsed().as_secs_f64()
        );
        let Loaded::Node { data, .. } = loaded else {
            unreachable!()
        };
        return (seed, data.events);
    }
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
    let scale = hyperghost::Scale::perp(2);
    let ck = |h: u64| {
        read_checkpoint_file(
            format!("{dir}/sol_{h}_l4_checkpoint.json.gz"),
            "SOL",
            scale,
            Some(h),
        )
        .unwrap()
    };
    let cks = [ck(1_260_150_000), ck(1_260_160_000)];
    let data = NodeReader::new("SOL", scale)
        .read(
            open(format!(
                "{dir}/sol_1260150001_1260160000_node_raw_book_diffs.jsonl.gz"
            ))
            .unwrap(),
            open(format!(
                "{dir}/sol_1260150001_1260160000_node_fills.jsonl.gz"
            ))
            .unwrap(),
        )
        .unwrap();
    let (window, _) = verified_replay(&data, &cks, hyperghost::replay::ReplayConfig::default())
        .unwrap_or_else(|v| panic!("refusing to benchmark: {v}"));
    let seed = window.into_replay().book().clone();
    println!("input: node fixture, SOL ({} events)", data.events.len());
    println!(
        "from compressed files to verified events: {:.3} s",
        t.elapsed().as_secs_f64()
    );
    (seed, data.events)
}

/// What was loaded, the time of each step from the compressed files to
/// verified events, and the peak memory after them.
fn print_ingest(f: &common::Fixture) {
    println!(
        "input: {}, {} ({} events)",
        f.dir.display(),
        f.coin,
        f.joined.events.len()
    );
    println!("from compressed files to verified events, one run:");
    for (step, took) in &f.ingest {
        println!("  {step:<31} {:>8.3} s", took.as_secs_f64());
    }
    let total: f64 = f.ingest.iter().map(|(_, took)| took.as_secs_f64()).sum();
    #[allow(clippy::cast_precision_loss)]
    let m = f.joined.events.len() as f64;
    println!(
        "  {:<31} {total:>8.3} s, {:.2} M events/s",
        "total",
        m / total / 1e6
    );
    println!(
        "book structure: the whole book checked after {} of {} blocks",
        f.whole_book_checks, f.blocks
    );
    match f.peak_rss {
        Some(bytes) => println!("peak resident memory: {} MB", bytes / (1 << 20)),
        None => println!("peak resident memory: not measured on this system"),
    }
}

fn main() {
    let (seeded, owned);
    if std::env::var_os("HYPERGHOST_NODE").is_some() {
        let (book, events) = node_input();
        seeded = book;
        owned = events;
    } else {
        let f = common::load();
        print_ingest(&f);
        seeded = f.joined.seeded_book().unwrap();
        owned = f.joined.events;
    }
    let events = &owned;
    #[allow(clippy::cast_precision_loss)]
    let n = events.len() as f64;

    let passes = passes(events.len());
    let mut samples = Vec::with_capacity(events.len() * passes);
    let mut overhead = Vec::with_capacity(events.len());
    let mut wall_ns = 0u128;

    for pass in 0..=passes {
        let mut book = seeded.clone();
        let t_pass = Instant::now();
        for e in events {
            let t0 = Instant::now();
            black_box(book.apply(black_box(e))).unwrap();
            let dt = t0.elapsed().as_nanos();
            if pass > 0 {
                samples.push(u64::try_from(dt).unwrap());
            }
        }
        if pass > 0 {
            wall_ns += t_pass.elapsed().as_nanos();
        }
    }
    for _ in 0..events.len() {
        let t0 = Instant::now();
        let dt = black_box(t0).elapsed().as_nanos();
        overhead.push(u64::try_from(dt).unwrap());
    }
    samples.sort_unstable();
    overhead.sort_unstable();

    // Untimed throughput: the replay driver over the whole fixture.
    let mut best = f64::MAX;
    for _ in 0..passes {
        let book = seeded.clone();
        let t = Instant::now();
        // Node data skips blocks that do not touch the coin.
        let cfg = hyperghost::replay::ReplayConfig {
            check_heights: false,
            ..hyperghost::replay::ReplayConfig::default()
        };
        let mut r = hyperghost::replay::Replay::new(book, events, cfg);
        black_box(r.run(|_, _| {}).unwrap());
        best = best.min(t.elapsed().as_secs_f64());
    }

    println!("per-update latency, ns (timer included), {passes} passes:");
    for (name, p) in [
        ("p50", 0.50),
        ("p90", 0.90),
        ("p99", 0.99),
        ("p99.9", 0.999),
    ] {
        println!("  {name:>6} {:>6}", pct(&samples, p));
    }
    println!("     max {:>6}", samples[samples.len() - 1]);
    println!(
        "timer pair overhead, ns: p50 {} p99 {}",
        pct(&overhead, 0.5),
        pct(&overhead, 0.99)
    );
    #[allow(clippy::cast_precision_loss)]
    let timed = wall_ns as f64 / 1e9 / passes as f64;
    println!(
        "throughput with per-update timing: {:.1} M updates/s",
        n / timed / 1e6
    );
    println!(
        "throughput, replay driver, best of {passes}: {:.1} M updates/s ({:.2} ms per pass)",
        n / best / 1e6,
        best * 1e3
    );
}
