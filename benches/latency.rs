//! Per-update latency: times every book update of the input individually
//! and reports percentiles. Criterion reports batch means, not tails, so the
//! p50/p99 numbers come from here (DESIGN.md section 8).
//!
//! Each sample brackets one `Book::apply` with `Instant::now()`. The cost of
//! the timer pair itself is measured and reported so it can be subtracted.
//!
//! The input is the committed fixture, or the extract in the directory
//! named by `HL_REPLAY_DATA` (see `docs/benchmarks.md`). The bench also
//! prints how long the input took from compressed files to verified events,
//! and the memory that took.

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

fn main() {
    let f = common::load();
    let events = &f.joined.events;
    #[allow(clippy::cast_precision_loss)]
    let n = events.len() as f64;
    println!("input: {} ({} events)", f.dir.display(), events.len());
    println!("from compressed files to verified events, one run:");
    for (step, took) in &f.ingest {
        println!("  {step:<28} {:>8.3} s", took.as_secs_f64());
    }
    let total: f64 = f.ingest.iter().map(|(_, took)| took.as_secs_f64()).sum();
    println!(
        "  {:<28} {total:>8.3} s, {:.2} M events/s",
        "total",
        n / total / 1e6
    );
    match f.peak_rss {
        Some(bytes) => println!("peak resident memory: {} MB", bytes / (1 << 20)),
        None => println!("peak resident memory: not measured on this system"),
    }

    let passes = passes(events.len());
    let seeded = f.joined.seeded_book().unwrap();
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
        let mut r = hl_replay::replay::Replay::new(
            book,
            events,
            hl_replay::replay::ReplayConfig::default(),
        );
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
