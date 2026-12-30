//! Throughput of each stage (criterion), on the committed fixture or on the
//! extract in the directory named by `HYPERGHOST_DATA`, of the coin named by
//! `HYPERGHOST_COIN` when it is not BTC (see `docs/benchmarks.md`).

// criterion's macros generate undocumented items.
#![allow(missing_docs)]

use std::hint::black_box;

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use hyperghost::oxford::{self, diff::parse_diffs};
use hyperghost::reconcile;
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{OrderId, SimConfig, Simulator, Tif};
use hyperghost::strategy::{Ctx, NoOp, Runner, Strategy};
use hyperghost::{Px, Side, Sz};

#[allow(missing_docs, dead_code)]
mod common;

fn benches(c: &mut Criterion) {
    let f = common::load();
    let n_events = f.joined.events.len() as u64;
    let name = if std::env::var_os("HYPERGHOST_DATA").is_some() {
        "extract"
    } else {
        "fixture"
    };
    let mut g = c.benchmark_group(name);
    g.sample_size(30);

    // One parser at a time, on one thread. Loading runs them side by side
    // (`oxford::read_window`); `cargo bench --bench latency` times that.
    let texts = f.texts();
    g.throughput(Throughput::Elements(f.statuses.len() as u64));
    g.bench_function("parse_statuses", |b| {
        b.iter(|| oxford::parse_statuses(black_box(&texts.statuses)).unwrap());
    });

    g.throughput(Throughput::Elements(f.trades.len() as u64));
    g.bench_function("parse_trades", |b| {
        b.iter(|| oxford::parse_trades(black_box(&texts.trades), &f.coin, f.scale).unwrap());
    });

    g.throughput(Throughput::Elements(n_events));
    g.bench_function("parse_diffs", |b| {
        b.iter(|| parse_diffs(black_box(&texts.diffs), &f.coin, f.scale).unwrap());
    });

    let diffs = parse_diffs(&texts.diffs, &f.coin, f.scale).unwrap();
    drop(texts);
    g.bench_function("join", |b| {
        b.iter(|| {
            oxford::join(
                black_box(&diffs),
                black_box(&f.statuses),
                black_box(&f.trades),
                f.scale,
            )
        });
    });

    g.bench_function("reconcile", |b| {
        b.iter(|| {
            reconcile::replay_oxford(black_box(&f.joined), black_box(&f.statuses), f.scale).unwrap()
        });
    });

    // The hot path: seeded book in, every block applied. Book cloning is
    // setup and is excluded from the timing.
    let seeded = f.joined.seeded_book().unwrap();
    g.bench_function("replay_apply", |b| {
        b.iter_batched(
            || seeded.clone(),
            |book| {
                let mut r = Replay::new(book, black_box(&f.joined.events), ReplayConfig::default());
                r.run(|_, _| {}).unwrap()
            },
            BatchSize::LargeInput,
        );
    });

    // The same replay under the strategy runner (ROADMAP.md M12): with a
    // strategy that never acts, and with one that quotes both sides at the
    // touch every 50 blocks and pulls each quote 20 blocks later.
    g.bench_function("runner_noop", |b| {
        b.iter_batched(
            || seeded.clone(),
            |book| {
                let r = Replay::new(book, black_box(&f.joined.events), ReplayConfig::default());
                Runner::new(Simulator::unverified(r, SimConfig::default()), NoOp)
                    .run()
                    .unwrap()
            },
            BatchSize::LargeInput,
        );
    });
    g.bench_function("runner_quoter", |b| {
        b.iter_batched(
            || seeded.clone(),
            |book| {
                let r = Replay::new(book, black_box(&f.joined.events), ReplayConfig::default());
                let sim = Simulator::unverified(r, SimConfig::default());
                Runner::new(sim, Quoter::default()).run().unwrap()
            },
            BatchSize::LargeInput,
        );
    });
    // A market maker: five quotes a side, all pulled and sent again after
    // every block. What it costs over `runner_noop` must not grow with the
    // orders it has already sent.
    g.bench_function("runner_requoter", |b| {
        b.iter_batched(
            || seeded.clone(),
            |book| {
                let r = Replay::new(book, black_box(&f.joined.events), ReplayConfig::default());
                let sim = Simulator::unverified(r, SimConfig::default());
                Runner::new(sim, Requoter::default()).run().unwrap()
            },
            BatchSize::LargeInput,
        );
    });
    g.finish();
}

#[derive(Default)]
struct Requoter(Vec<OrderId>);

impl Strategy for Requoter {
    fn on_block(&mut self, ctx: &mut Ctx<'_, '_>) {
        for id in self.0.drain(..) {
            ctx.cancel(id);
        }
        if let (Some(bid), Some(ask)) = (ctx.book().best_bid(), ctx.book().best_ask()) {
            for i in 0..5 {
                let (b, a) = (Px(bid.0 - i), Px(ask.0 + i));
                self.0.push(ctx.submit(Side::Bid, b, Sz(100), Tif::Alo));
                self.0.push(ctx.submit(Side::Ask, a, Sz(100), Tif::Alo));
            }
        }
    }
}

#[derive(Default)]
struct Quoter(Vec<(u64, OrderId)>);

impl Strategy for Quoter {
    fn on_block(&mut self, ctx: &mut Ctx<'_, '_>) {
        let index = ctx.block().unwrap().index;
        if index.is_multiple_of(50) {
            if let (Some(bid), Some(ask)) = (ctx.book().best_bid(), ctx.book().best_ask()) {
                self.0
                    .push((index, ctx.submit(Side::Bid, bid, Sz(100), Tif::Alo)));
                self.0
                    .push((index, ctx.submit(Side::Ask, ask, Sz(100), Tif::Alo)));
            }
        }
        for &(at, id) in &self.0 {
            if index == at + 20 {
                ctx.cancel(id);
            }
        }
        self.0.retain(|&(at, _)| index < at + 20);
    }
}

criterion_group!(group, benches);
criterion_main!(group);
