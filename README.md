# hl-replay

[![CI](https://github.com/justinalick/hl-replay/actions/workflows/ci.yml/badge.svg)](https://github.com/justinalick/hl-replay/actions/workflows/ci.yml)

An execution simulator for Hyperliquid's order-by-order (L4) book, in Rust and Python. It replays the Oxford L4 dataset block by block with Hyperliquid's in-block ordering, tracks exact queue position, and fills hypothetical orders against real flow with latency in blocks. **Would my order have filled, when, and what was ahead of it?**

It models Hyperliquid as of December 2025: plain FIFO, no priority fees.

## Results

Two hours of BTC (2025-12-01 00:00-02:00 UTC); CI checks its first three minutes.

| | |
|---|---|
| **Correct** | Every replayed fill is Oxford's next trade: **141,934 of 141,934**. A twin at the queue position of each of 106,740 traded orders fills exactly as the real one: **0 mismatches** (resized orders excluded: 1.3% here, 6-29% per coin in the study, [details](docs/correctness.md)). |
| **Deterministic** | Same replay digest on Linux x86 and macOS ARM. |
| **Fast** | **78 ns p50, 327 ns p99** per book update over an hour (5.0 M updates); **18.7 M updates/s**; **zero heap allocations** in the replay. |

Studies on 681 coin-hours of BTC, ETH and SOL (plans committed first, day-clustered bootstrap, Holm; before fees):

| Question | Answer, pooled | Report |
|---|---|---|
| What does cancels-before-takers keep from trading? | **Being recomputed** after an outside audit found an allocation bug (fixed). 0.3.0's 9.35% of maker notional is **not added volume**: most are fills moved from other makers. | [cancel-first.md](docs/cancel-first.md) |
| What is the front of the queue worth? | **+0.125 bps** at 10 s, front versus joining at the back [+0.094, +0.156]; within it, about zero. | [queue-value.md](docs/queue-value.md) |
| What does a block of latency cost a post-only quoter? | **-0.077 bps** of 1 s markout per fill [-0.087, -0.068]. | [latency.md](docs/latency.md) |
| What does post-only-before-takers hand new post-only orders? | 10.5% of traded size, **provisional** ([issue 30](https://github.com/justinalick/hl-replay/issues/30)). | [priority-rules.md](docs/priority-rules.md) |
| Which takers are expensive for makers? | **TWAP slices are cheap:** +0.44 bps at 10 s against -0.53 for other takers. | [toxicity.md](docs/toxicity.md) |

## Architecture

```mermaid
flowchart LR
    A["Oxford files"] --> B["join<br/>src/oxford"] --> C["reconcile<br/>src/reconcile"] --> D["block replay<br/>src/replay"]
    D --> E["book"]
    D --> F["simulator"]
    D --> G["studies"]
    D --> H["Python, hftbacktest"]
```

1. **Join.** Diffs take their order's status time; fills take their trade's time.
2. **Reconcile first.** 28 checks of each stream against the other two; any violation stops the run.
3. **Replay by block.** Post-only and other non-taking actions, then cancels, then GTC and IOC orders.
4. **Book.** Integer prices and sizes; a slab with intrusive FIFO lists makes add, fill and cancel O(1). The hot path never allocates.
5. **Hypothetical orders.** They never change historical flow; they fill when trades consume the queue ahead or cross their price. Actions land `k` blocks after submission. Hyperliquid's tick and $10 minimum are enforced on request (always in Python).
6. **Strategies.** Rust or Python, called every block; P&L net of fees.

Design: [DESIGN.md](DESIGN.md). [Watch the replay in the browser](https://justinalick.com/projects/hl-replay/viewer/).

## Benchmarks

| Measure | Fixture (173,367 updates) | Hour (5,008,093 updates) |
|---|---:|---:|
| Per-update latency, p50 / p99 | 66 / 187 ns | 78 / 327 ns |
| Replay throughput | 25.3 M updates/s | 18.7 M updates/s |
| Heap allocations in the replay | 0 | 0 |
| Compressed files to verified replay | 0.15 s | 6.96 s |

Medians on a shared 4-vCPU VM after reconciling; the last row on rustc 1.97, the rest 1.100.1 ([benchmarks.md](docs/benchmarks.md)).

## Correctness

- 28 reconciliation checks, each unit-tested with a failing input, ran on all 681 study hours (1.03 B events).
- Fault injection: 20 of 23 corruption kinds always caught.
- An executable spec from the design notes must match the engine every block; 13 seeded bugs fail it.
- Mutation testing: tests kill 1,085 of 1,095 building mutants.
- A second reconstructor (oxarchive) agrees at every fixture block.

No public book snapshots exist to check against. Full list: [correctness.md](docs/correctness.md).

## Quick start

```python
import hl_replay  # pip install hl-replay

r = hl_replay.OxfordReplay(
    "tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz",
    "tests/fixtures/oxford/btc_20251201_00_order_statuses.bin.gz",
    "tests/fixtures/oxford/btc_20251201_00_trades.jsonl.gz",
    coin="BTC",
)                              # raises if the files do not reconcile
top = r.top_of_book(depth=5)   # Polars, one row per block
```

Rust, strategies, export, reproduction: [usage.md](docs/usage.md).

## Limitations

- Oxford data only: BTC, ETH, SOL, December 2025.
- No market impact unless opted in; nobody reacts.
- Untouched resting orders are invisible; real queues can be longer.
- Files are read whole: a BTC hour needs 2 GB.

## Status and license

Version 0.3.0; 0.4.0 in progress ([ROADMAP.md](ROADMAP.md), [CHANGELOG.md](CHANGELOG.md)). Rust 1.85+. [Contributing](CONTRIBUTING.md); commits are scanned by gitleaks.

Code: MIT or Apache-2.0. The fixture and `viewer/clip.json` are a modified extract of the Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441)), under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/); see [ATTRIBUTION.md](tests/fixtures/oxford/ATTRIBUTION.md). The fixture keeps numeric user ids; it is not anonymized.
