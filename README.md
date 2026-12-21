# hl-replay

[![CI](https://github.com/justinalick/hl-replay/actions/workflows/ci.yml/badge.svg)](https://github.com/justinalick/hl-replay/actions/workflows/ci.yml)

**Would my order have filled on Hyperliquid, when, and how much was ahead of it?**

hl-replay rebuilds Hyperliquid's order-by-order (L4) book from your node's output or the public Oxford L4 dataset, checks it against the node's own book checkpoints, and fills hypothetical orders against the real flow with exact queue position and latency in blocks (offline, blocks that touch the coin: about 86 ms each for SOL; live, chain blocks: about 71 ms; [details](docs/live.md)). Rust core, Python bindings, any perp or HIP-3 market, current matching rules.

## Evidence

| | |
|---|---|
| **Correct** | On the 10,000-block SOL node fixture (in CI), the replayed book equals the node's next checkpoint **exactly**: 11,939 orders, queue order in all 9,255 levels ([correctness.md](docs/correctness.md)). Following a mainnet node live for 4 hours, it matched **23 of 23** checkpoints ([live.md](docs/live.md)). Any mismatch stops the run. |
| **Fill model, held out** | Hide a real resting order, submit a copy, compare fills. Recovers **61.2%** of real fill notional [95% CI 55.3, 67.1] on Oxford data (120 coin-hours over 10 days, plan committed first) and **60.5%** [54.6, 65.6] on 2026 node data (one evening). It errs toward too few fills ([fidelity.md](docs/fidelity.md)). |
| **Fast** | **78 ns p50, 327 ns p99** per book update on an hour of Oxford BTC, **18.7 M updates/s**, **zero heap allocations** in the replay. A node update costs about 30% more than an Oxford one measured alongside it ([benchmarks.md](docs/benchmarks.md)). |
| **Deterministic** | Same replay digest on Linux x86 and macOS ARM. |

**What the evidence does not show**

- **Orders that pay a priority fee are untested.** They took 23.3% of maker fill notional in the node test, and the test cannot hold them out ([fidelity-node.md](docs/fidelity-node.md)).
- **"0 false fills" is a consistency check, not a result.** 99.7% of copies sit at or behind the real order, where they can only fill on a trade that would have filled it ([why](docs/fidelity.md#false-fills-a-consistency-check)).
- Nobody reacts to your orders (an opt-in first-order impact model aside). Files load whole: an hour of BTC needs 2 GB. Benchmarks come from shared cloud VMs: on a slower one the same hour measures 102 / 366 ns, for 0.3.0 and 0.5.4 alike ([recheck](docs/benchmarks.md#rechecked-on-054-2026-12-18)).

## Try it

```text
pip install hl-replay     # Python 3.9+
cargo install --locked hl-replay   # the hl-replay command, Rust 1.85+
```

```python
import hl_replay, polars as pl

r = hl_replay.NodeReplay(**hl_replay.node_fixture_paths())  # 12 min of SOL from a node, Dec 2026, ships with the package

class Bid(hl_replay.Strategy):  # rest 10 SOL 1 cent under the best bid, note the queue ahead of it
    ahead = None
    def on_start(self, ctx): ctx.submit("bid", round(ctx.best_bid - 0.01, 3), 10, "alo")
    def on_block(self, ctx):
        if self.ahead is None and 0 in ctx.resting: self.ahead = ctx.resting[0][3]

b = Bid()
fills = r.simulate(b, latency=2).fills
print(f"{b.ahead} SOL ahead at entry")
print(fills.group_by("height", pl.from_epoch("ts_ns", "ns").alias("time"), "px", maintain_order=True).agg(pl.col("sz").sum().round(2)))
```

```text
548.39 SOL ahead at entry
shape: (1, 4)
┌────────────┬───────────────────────────────┬────────┬──────┐
│ height     ┆ time                          ┆ px     ┆ sz   │
│ ---        ┆ ---                           ┆ ---    ┆ ---  │
│ i64        ┆ datetime[ns]                  ┆ f64    ┆ f64  │
╞════════════╪═══════════════════════════════╪════════╪══════╡
│ 1260150340 ┆ 2026-12-16 19:16:55.790008363 ┆ 53.862 ┆ 10.0 │
└────────────┴───────────────────────────────┴────────┴──────┘
```

CI runs this from a clean wheel install and fails if the output changes. The `hl-replay` command (`check`, `extract`, `own-orders`, `export hftbacktest`, `live`; `serve` with `--features server`) comes with `cargo install`, not the wheel: [usage](docs/usage.md).

No node? `hl_replay.data.coverage()` lists the public data, and `hl_replay.data.fetch_oxford("ETH", "2025-12-09T14:00Z", minutes=10, dest="oxford")` fetches a window of the Oxford L4 dataset (BTC, ETH, SOL, December 2025) for `OxfordReplay`. Anything from 2026 needs your own node: [data](docs/data.md).

## What the rules are worth

Studies on 681 Oxford coin-hours (plans committed first, day-clustered bootstrap, Holm; before priority fees):

| Question | Answer, pooled |
|---|---|
| What does Hyperliquid's cancels-before-takers rule change? | Mostly **who** trades: **10.3%** of maker notional would move to quotes that canceled, **at most 0.9%** is added; those fills mark **-0.49 bps** worse at 1 s [-0.63, -0.36] ([cancel-first.md](docs/cancel-first.md)). |
| What is the front of the queue worth? | **+0.125 bps** at 10 s versus the back [+0.094, +0.156] in the original study. [The start-time correction has not yet been evaluated across the full sample.](docs/queue-value.md#sampling-timing-and-reproducibility) |
| What does one block of latency cost a post-only quoter? | **-0.077 bps** of 1 s markout per fill [-0.087, -0.068] ([latency.md](docs/latency.md)). |

## Execution tools (experimental)

Twelve offline tools ([guide](docs/execution-tools.md)): the cost of a size on a book snapshot, shortfall from your own fills export, missed-fill markouts, take-versus-post and priority-fee comparisons. Tested on the bundled fixtures only. The wheel includes them; for the command, `cargo install --locked hl-replay --features tools`.

From a checkout, `cargo run -- matching --json` runs nine bid cases. Add `--suite v3` before `--json` for 12 ask and replacement cases. Compare [per-block traces](docs/execution-tools.md#locate-the-first-differing-block), run seeded scenarios, [score recorded orders](docs/execution-tools.md#check-recorded-orders), [reconstruct historical fills](docs/execution-tools.md#reconstruct-historical-fills), or [backtest fill probabilities](docs/execution-tools.md#forecast-maker-fills). Use [matching verification](docs/execution-tools.md#12--compare-matching-engines) to compare another engine's fills, cancellations and queue positions offline.

## How it works

```mermaid
flowchart LR
    N["node files"] --> M["read + checkpoints<br/>src/node"] --> D
    A["Oxford files"] --> B["join<br/>src/oxford"] --> C["reconcile<br/>src/reconcile"] --> D["block replay<br/>src/replay"]
    D --> E["book"]
    D --> F["simulator"]
    D --> G["studies"]
    D --> H["Python, hftbacktest"]
```

1. **Check:** node checkpoints, or 28 cross-checks of Oxford's three files; any failure stops the run.
2. **Replay by block** in Hyperliquid's order: post-only, then cancels, then GTC and IOC. Integer prices, O(1) book updates.
3. **Simulate:** a hypothetical order fills when trades consume the queue ahead of it or cross its price.

Tests: 20 of 23 injected corruption kinds always caught, a reference matcher catches 13 seeded engine bugs and targeted tests 8 seeded priority-fee bugs, 1,085 of 1,095 mutants killed (a 2026-12-13 run on 0.1.2-era code; node, live and priority code added since was never mutation-tested) ([correctness.md](docs/correctness.md)). Every number we had to correct: [corrections.md](docs/corrections.md). Design: [DESIGN.md](DESIGN.md). [Watch a replay in the browser](https://justinalick.com/projects/hl-replay/viewer/).

## Status and license

Version 0.6.0 ([CHANGELOG.md](CHANGELOG.md), [ROADMAP.md](ROADMAP.md), [Contributing](CONTRIBUTING.md)). Guides: [usage](docs/usage.md), [live](docs/live.md), [websocket server](docs/server.md), [priority fees](docs/priority-fees.md), [multi-market](docs/multi-market.md), [hftbacktest export](docs/hftbacktest.md). Experimental [local market terminal](terminal/README.md): live node queues, Oxford or verified node archives, and a public WebSocket recorder and scanner.

Code: MIT or Apache-2.0. The fixture and `viewer/clip.json` are a modified extract of the Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441)), under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/); see [ATTRIBUTION.md](tests/fixtures/oxford/ATTRIBUTION.md). Node fixture: our own node, addresses pseudonymized ([README](tests/fixtures/node/README.md)).
