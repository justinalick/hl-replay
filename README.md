# hl-replay

[![CI](https://github.com/justinalick/hl-replay/actions/workflows/ci.yml/badge.svg)](https://github.com/justinalick/hl-replay/actions/workflows/ci.yml)

An execution simulator for Hyperliquid's order-by-order (L4) book, in Rust with Python bindings. It replays the open Oxford L4 dataset with Hyperliquid's in-block ordering (post-only orders, then cancels, then takers), tracks exact queue position, and fills your hypothetical orders against real flow with latency counted in batches.

Rebuilding the book from L4 data is a solved problem. hl-replay is about what comes after: **would my order have filled, when, and what was the queue in front of it?**

## Results in one screen

All numbers are on real data: Oxford L4, BTC, 2025-12-01 (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720, CC BY 4.0).

| | |
|---|---|
| **Correct** | One hour (5.0 M book events) reconciles at every one of 37,373 timestamp groups. A virtual copy placed at the queue position of each of the 75,748 orders that traded fills **exactly** as the real order did: 100,971 trades, **0 mismatches**. |
| **Deterministic** | The same replay digest on Linux x86 and macOS ARM in CI, every run. |
| **Fast** | **73 ns p50, 286 ns p99** per book update; **19 M updates/s** for the batch replay; **zero heap allocations** on the hot path (tested). |
| **Useful** | Study: Hyperliquid runs cancels before takers in each batch. Without that rule, makers would have been filled on **1,293 BTC ($114.5 M, 13% of the hour's volume)** they were trying to cancel. Marked to the mid 1 s later those fills average **-0.07 bps**, against **+1.16 bps** for fills that happened. The rule screens out fills about 1.2 bps worse than average. One hour of one coin in a falling market, behavior held fixed: [method and caveats](docs/cancel-first.md). |

## Architecture in five minutes

```mermaid
flowchart LR
    A["Oxford L4 files<br/>order statuses (54-byte records)<br/>book diffs (JSON lines)"] --> B["ingest + join<br/>src/oxford"]
    B -->|"timestamped events + seed orders"| C["reconcile<br/>src/reconcile"]
    C -->|"verified or the run fails"| D["batch replay<br/>src/replay"]
    D --> E["Book<br/>src/book"]
    D -->|"observer hooks per phase"| F["simulator<br/>src/sim"]
    D --> G["cancel-first study<br/>src/study"]
    D --> H["hftbacktest .npy export<br/>src/hftbacktest"]
    D --> I["Python / Polars<br/>python/"]
```

1. **Join two streams.** Oxford's book diffs say what changed but carry no time and no reason; its order statuses carry both. Each diff takes the time and reason of its order's matching status (DESIGN.md section 5). Orders resting before the window are seeded from the first time the data touches them.
2. **Reconcile before anything else.** The data has no snapshots, so correctness is checked as invariants (linked lists, level totals, uncrossed book at every timestamp group) plus cross-checks between the streams (every add matches its status's side, price and size). Benchmarks, the simulator, the study and the bindings all refuse unverified data.
3. **Replay in batches.** Hyperliquid sorts each batch of actions: actions that place no GTC or IOC order (including post-only), then cancels, then GTC and IOC. A batch is a run of events whose sort category never decreases, so each batch has three phases. Oxford has no block numbers, so the batch is inferred from the data (DESIGN.md D3).
4. **The book.** Prices and sizes are exact integers (no floats). Orders live in a slab with intrusive doubly linked FIFO levels, so add, fill, cancel and insert-before are O(1) after one hash lookup. Price levels are a sorted `Vec` with the best price at the end, so the touch is the cheap end. Everything is pre-sized, so the hot path never allocates.
5. **Hypothetical orders.** A simulated order never changes historical flow. It records the historical orders ahead of it at its price; it fills when trades consume that queue and reach orders behind it, or when trades print through its price. Cancels ahead move it up but never fill it. Actions land `k` batches after submission, in the phase the sort puts them in. The model is validated against every historical trade (`sim::validate_queue_model`).

Full design, data formats and the decisions behind them: [DESIGN.md](DESIGN.md).

## Benchmarks

Committed fixture: 173,367 BTC book updates over three minutes. Every bench reconciles the replay before timing it.

| Measure | Result |
|---|---|
| Per-update latency, p50 / p90 / p99 / p99.9 | 73 / 135 / 286 / 437 ns |
| Batch replay throughput (hot path) | 19.2 M updates/s (9.1 ms per fixture, criterion median) |
| Parse order statuses | 124 M records/s |
| Parse book diffs (JSON) | 2.85 M diffs/s |
| Heap allocations in the replay loop | 0 |

Machine: shared 4-vCPU cloud VM (Intel Xeon @ 2.30 GHz), Linux, rustc 1.100.1. Latency includes a 22 ns timer pair. Treat these as indicative; ingest, not the book, is the bottleneck end to end. Details: [docs/benchmarks.md](docs/benchmarks.md). Reproduce: `cargo bench --bench latency` and `cargo bench --bench replay`.

## How correctness is checked

- **Reconciliation** at every timestamp group, on the fixture in CI and on a full hour locally.
- **Queue model vs history:** a twin of every traded order must match its fills by the end of every timestamp group (fixture in CI: 3,246 trades; full hour: 100,971; both with 0 mismatches).
- **Property tests** of the book against a simple reference model (proptest).
- **Golden digest** of the replay's output after every batch, the same on Linux and macOS.
- **Allocation test:** a counting allocator proves the replay loop allocates nothing.
- **Export round trip:** the hftbacktest file reads back exactly and rebuilds the same final book.

## Quick start

Rust, placing a simulated post-only bid at the touch on the committed fixture (adapted from the crate doctest in `src/lib.rs`):

```rust
use std::num::NonZeroU64;
use std::path::Path;

use hl_replay::oxford::{self, diff::parse_diffs};
use hl_replay::reconcile::replay_oxford;
use hl_replay::replay::{Replay, ReplayConfig};
use hl_replay::sim::{SimConfig, Simulator, Tif};
use hl_replay::{Scale, Side, Sz};

let dir = Path::new("tests/fixtures/oxford");
let scale = Scale::for_coin("BTC").unwrap();
let statuses = oxford::parse_statuses(&oxford::read_gz(&dir.join("btc_20251201_00_order_statuses.bin.gz"))?)?;
let diffs = parse_diffs(&oxford::read_gz(&dir.join("btc_20251201_00_book_diffs.jsonl.gz"))?, "BTC", scale)?;
let joined = oxford::join(&diffs, &statuses, scale);
replay_oxford(&joined, &statuses, scale)?; // fails on any inconsistency

let replay = Replay::new(joined.seeded_book()?, &joined.events, ReplayConfig::default());
let mut sim = Simulator::new(replay, SimConfig { latency: NonZeroU64::new(2).unwrap(), ..SimConfig::default() });
let bid = sim.book().best_bid().unwrap();
let id = sim.submit(Side::Bid, bid, Sz(100), Tif::Alo); // 0.001 BTC
while let Some(batch) = sim.step() {
    batch?;
    println!("{:?} {:?}", sim.order(id).status, sim.queue_position(id));
}
```

Python (`pip install ./python` from a clone):

```python
import hl_replay

r = hl_replay.OxfordReplay(
    "tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz",
    "tests/fixtures/oxford/btc_20251201_00_order_statuses.bin.gz",
)
events = r.events()            # Polars: one row per book event
top = r.top_of_book(depth=5)   # Polars: one row per batch, top five levels
```

Export to [hftbacktest](https://github.com/nkaz001/hftbacktest)'s L3 feed format:

```text
cargo run --release --example export_hftbacktest -- \
    tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz \
    tests/fixtures/oxford/btc_20251201_00_order_statuses.bin.gz BTC btc_l3.npy
```

Reproduce the cancel-first study on the full hour (streams the hour's archive members from Zenodo and writes 88 MB; expected SHA-256 values are in [docs/cancel-first.md](docs/cancel-first.md)):

```text
python3 -I scripts/extract_oxford_fixture.py --seconds 3590 --out data/oxford_1h
cargo run --release --example cancel_first -- \
    data/oxford_1h/btc_20251201_00_book_diffs.jsonl.gz \
    data/oxford_1h/btc_20251201_00_order_statuses.bin.gz BTC
```

## Limitations

- **Oxford data only** in v0.1. Hyperliquid node output (which has block numbers) is designed for but not built (ROADMAP.md backlog).
- **BTC only.** Each coin needs its size decimals; BTC is the only one verified against data.
- **Batches are inferred**, not read from blocks. Latency is in batches.
- **No market impact.** Simulated orders do not change what historical traders did.
- **Orders the data never touches are invisible.** An order resting untouched through the whole window cannot be seen, so a simulated order may have more queue ahead than the replay shows. Longer windows shrink this.
- **Plain FIFO.** Correct for the December 2025 data; Hyperliquid added priority fees in 2026, which the event type supports (`insert_before`) but the Oxford data does not contain.

## Status

v0.1. Scope and acceptance criteria: [ROADMAP.md](ROADMAP.md). New features wait for v0.1 and an approved issue.

## Data

Fixtures come only from the Oxford dataset, cut by [scripts/extract_oxford_fixture.py](scripts/extract_oxford_fixture.py) (byte-reproducible, user addresses stripped). No vendor data is used or redistributed.

J. Albers, M. Cucuringu, S. Howison, A. Y. Shestopaloff, "An Open Book: Level 4 Order Book Data from the Hyperliquid Exchange," SSRN 6465720 (2026). Data: [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441), licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
