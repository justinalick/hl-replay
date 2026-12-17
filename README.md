# hl-replay

[![CI](https://github.com/justinalick/hl-replay/actions/workflows/ci.yml/badge.svg)](https://github.com/justinalick/hl-replay/actions/workflows/ci.yml)

An execution simulator for Hyperliquid's order-by-order (L4) book, in Rust and Python. Point it at your node's files: it rebuilds the book at any block (L4/L2 export), checks it against the node's checkpoints, tracks exact queue position (priority-fee jumps included), and fills hypothetical orders against real flow with latency in blocks (about 70 ms each). **Would my order have filled, when, and what was ahead of it?**

**How wrong is it?** On Oxford data (Dec 2025, before priority fees), we hid 2.4 M resting orders (120 coin-hours, preregistered) and placed a copy (a *twin*) of each where the simulator puts any new order. Of the 17,551 that traded, it predicts **61%** of their fill notional (95% CI 55-67%, days bootstrapped). It filled none of the 2.38 M that never traded, but that is a [consistency check](docs/fidelity.md#false-fills-a-consistency-check): 99.7% of twins sit at or behind the real order. [fidelity.md](docs/fidelity.md)

**Data:** your node's output ([flags](docs/usage.md)), any perp or HIP-3 market (`xyz:GOLD` fixture included), current rules; or the public Oxford L4 dataset (BTC, ETH, SOL, December 2025). Or follow your node: a verified live L4 book ([live.md](docs/live.md); websocket: [server.md](docs/server.md)).

## Try it

```text
pip install hl-replay     # Python 3.9+
cargo install hl-replay   # the hl-replay command, Rust 1.85+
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

CI runs this from a clean wheel install and fails if the output changes. The command (`check`, `extract`, `own-orders`, `export hftbacktest`, `live`) does not come with the wheel: [install](docs/usage.md#install), [usage](docs/usage.md).

## Results

Oxford: two BTC hours (2025-12-01). Node: 10,000 SOL blocks (2026-12-16), checked in CI.

| | |
|---|---|
| **Correct on node data** | Replayed book equals the node's next checkpoint **exactly**: 11,939 orders, queue order in all 9,255 levels ([DESIGN.md 10.1](DESIGN.md#101-the-node-route-measured-2026-12-16)). |
| **Consistent on Oxford data** | Every replayed fill is Oxford's next trade: **141,934 of 141,934** ([details](docs/correctness.md)). |
| **Deterministic** | Same replay digest on Linux x86 and macOS ARM. |
| **Fast** | **78 ns p50, 327 ns p99** per book update over an hour; **18.7 M updates/s**; **zero heap allocations** ([benchmarks.md](docs/benchmarks.md)). |

Studies on 681 coin-hours (preregistered, day-clustered bootstrap, Holm; before fees):

| Question | Answer, pooled | Report |
|---|---|---|
| What does cancels-before-takers keep from trading? | Mostly **who** trades: **10.3%** of maker notional would move to canceled quotes, **at most 0.9%** is added; those fills mark **-0.49 bps** worse at 1 s [-0.63, -0.36]. | [cancel-first.md](docs/cancel-first.md) |
| What is the front of the queue worth? | **+0.125 bps** at 10 s versus joining at the back [+0.094, +0.156]. | [queue-value.md](docs/queue-value.md) |
| What does a block of latency cost a post-only quoter? | **-0.077 bps** of 1 s markout per fill [-0.087, -0.068]. | [latency.md](docs/latency.md) |

Also: [priority rules](docs/priority-rules.md) (provisional), [which takers hurt makers](docs/toxicity.md).

## Architecture

```mermaid
flowchart LR
    N["node files"] --> M["read + checkpoints<br/>src/node"] --> D
    A["Oxford files"] --> B["join<br/>src/oxford"] --> C["reconcile<br/>src/reconcile"] --> D["block replay<br/>src/replay"]
    D --> E["book"]
    D --> F["simulator"]
    D --> G["studies"]
    D --> H["Python, hftbacktest"]
```

1. **Checks**: node checkpoints or 28 Oxford cross-checks; any failure stops the run.
2. **Replay by block** in Hyperliquid's order: post-only, then cancels, then GTC and IOC. Integer book, O(1).
3. **Hypothetical orders** fill when trades consume the queue ahead or cross their price.

Design: [DESIGN.md](DESIGN.md). [Watch it in a browser](https://justinalick.com/projects/hl-replay/viewer/).

## Correctness

28 reconciliation checks ran on 681 hours; 20 of 23 injected corruption kinds are always caught; an executable spec catches 13 seeded bugs; tests kill 1,085 of 1,095 mutants. [correctness.md](docs/correctness.md); every number we had to correct: [corrections.md](docs/corrections.md).

## Limitations

- Nobody reacts to your orders (optional impact model aside). Fill sizes run low ([fidelity.md](docs/fidelity.md)).
- Files load whole: a BTC hour needs 2 GB.
- Simulated orders pay no priority fee without `replica_cmds` rates ([priority-fees.md](docs/priority-fees.md)). The held-out node fill test covers two hours (60.5% recall, [fidelity-node.md](docs/fidelity-node.md)); orders that pay one (23% of maker fills there) are untested.

## Status and license

Version 0.5.3 ([ROADMAP.md](ROADMAP.md), [CHANGELOG.md](CHANGELOG.md), [Contributing](CONTRIBUTING.md)).

Code: MIT or Apache-2.0. The fixture and `viewer/clip.json` are a modified extract of the Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441)), under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/); see [ATTRIBUTION.md](tests/fixtures/oxford/ATTRIBUTION.md). Node fixture: our own node, addresses pseudonymized ([README](tests/fixtures/node/README.md)).
