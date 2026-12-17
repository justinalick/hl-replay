# hl-replay

[![CI](https://github.com/justinalick/hl-replay/actions/workflows/ci.yml/badge.svg)](https://github.com/justinalick/hl-replay/actions/workflows/ci.yml)

An execution simulator for Hyperliquid's order-by-order (L4) book, in Rust and Python. Point it at your own node's files: it rebuilds the full book at any block (L4/L2 export), checks it against the node's own checkpoints, tracks exact queue position (including orders that paid to jump the queue), and fills hypothetical orders against real flow with latency in blocks (about 70 ms each). **Would my order have filled, when, and what was ahead of it?**

**Data:** your node's output (`--write-raw-book-diffs --write-fills --batch-by-block`), any perp, current rules; or the public Oxford L4 research dataset (BTC, ETH, SOL, December 2025).

**How wrong is it?** We hid 2.4 M real resting orders from Oxford replays (120 coin-hours; analysis plan committed before the run): the simulator never saw an order's own events, and a hypothetical copy of it (a *twin*) was placed where the simulator puts any new order. Of the 17,551 orders that really traded, it predicts **61%** of their fill notional (95% interval 55-67%, bootstrap over days). Of the 2.38 M that never traded, it filled **none**, including the 64k with nothing queued ahead. It misses most at the front of a price level (35% recovered): when a taker's size runs out inside your order, no other trade shows it, so there is nothing to fill on. [fidelity.md](docs/fidelity.md)

## Try it

```python
import hl_replay, polars as pl  # pip install hl-replay

r = hl_replay.NodeReplay(**hl_replay.node_fixture_paths())  # 12 min of SOL from a node, Dec 2026, ships with the package

class Bid(hl_replay.Strategy):  # rest 10 SOL 1 cent under the best bid, note the queue ahead of it
    ahead = None
    def on_start(self, ctx): ctx.submit("bid", round(ctx.best_bid - 0.01, 3), 10, "alo")
    def on_block(self, ctx):
        if self.ahead is None and 0 in ctx.resting: self.ahead = ctx.resting[0][3]

b = Bid()
fills = r.simulate(b, latency=2).fills
print(f"{b.ahead} SOL ahead at entry")
print(fills.group_by("block", pl.from_epoch("ts_ns", "ns").alias("time"), "px", maintain_order=True).agg(pl.col("sz").sum().round(2)))
```

```text
548.39 SOL ahead at entry
shape: (1, 4)
┌───────┬───────────────────────────────┬────────┬──────┐
│ block ┆ time                          ┆ px     ┆ sz   │
│ ---   ┆ ---                           ┆ ---    ┆ ---  │
│ i64   ┆ datetime[ns]                  ┆ f64    ┆ f64  │
╞═══════╪═══════════════════════════════╪════════╪══════╡
│ 293   ┆ 2026-12-16 19:16:55.790008363 ┆ 53.862 ┆ 10.0 │
└───────┴───────────────────────────────┴────────┴──────┘
```

CI runs this in a clean environment from the built wheel and fails if the output changes. Rust, rebuilds, strategies, export: [usage.md](docs/usage.md).

## Results

Oxford: two BTC hours (2025-12-01). Node: 10,000 SOL blocks (2026-12-16). CI checks both fixtures.

| | |
|---|---|
| **Correct on node data** | Replayed book equals the node's next checkpoint **exactly** (11,939 orders, queue order in all 9,255 levels); twins of 781 traded orders reproduce **931 of 931** fills, priority placements included ([DESIGN.md 10.1](DESIGN.md#101-the-node-route-measured-2026-12-16)). |
| **Consistent on Oxford data** | Every replayed fill is Oxford's next trade: **141,934 of 141,934**. Twins at the exact places of 106,740 traded orders, reading their trades, fill as they did: **0 mismatches**, a consistency check, not a prediction ([details](docs/correctness.md)). |
| **Deterministic** | Same replay digest on Linux x86 and macOS ARM. |
| **Fast** | **78 ns p50, 327 ns p99** per book update over an hour (5.0 M updates); **18.7 M updates/s**; **zero heap allocations** in the replay ([benchmarks.md](docs/benchmarks.md)). |

Studies on 681 coin-hours of BTC, ETH and SOL (plans committed first, day-clustered bootstrap, Holm; before fees):

| Question | Answer, pooled | Report |
|---|---|---|
| What does cancels-before-takers keep from trading? | Mostly **who** trades: **10.3%** of maker notional would move to canceled quotes, **at most 0.9%** is added; those fills mark **-0.49 bps** worse at 1 s [-0.63, -0.36]. | [cancel-first.md](docs/cancel-first.md) |
| What is the front of the queue worth? | **+0.125 bps** at 10 s, front versus joining at the back [+0.094, +0.156]; within it, about zero. | [queue-value.md](docs/queue-value.md) |
| What does a block of latency cost a post-only quoter? | **-0.077 bps** of 1 s markout per fill [-0.087, -0.068]. | [latency.md](docs/latency.md) |
| What does post-only-before-takers hand new post-only orders? | 10.5% of traded size, **provisional** ([issue 30](https://github.com/justinalick/hl-replay/issues/30)). | [priority-rules.md](docs/priority-rules.md) |
| Which takers are expensive for makers? | **TWAP slices are cheap:** +0.44 bps at 10 s against -0.53 for other takers. | [toxicity.md](docs/toxicity.md) |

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

1. **Node files** must equal every node checkpoint; **Oxford files** pass 28 cross-checks. Any violation stops the run.
2. **Replay by block** in Hyperliquid's order: post-only, then cancels, then GTC and IOC. Integer book, O(1) add, fill and cancel, no allocation on the hot path.
3. **Hypothetical orders** never change history; they fill when trades consume the queue ahead or cross their price, `k` blocks after submission.

Design: [DESIGN.md](DESIGN.md). [Watch it in a browser](https://justinalick.com/projects/hl-replay/viewer/).

## Correctness

28 reconciliation checks (each tested on a failing input) ran on all 681 study hours; 20 of 23 injected corruption kinds are always caught; an executable spec catches 13 seeded bugs; tests kill 1,085 of 1,095 mutants. [correctness.md](docs/correctness.md); every number we had to correct: [corrections.md](docs/corrections.md).

## Limitations

- No market impact unless opted in; nobody reacts. Fill sizes run low ([fidelity.md](docs/fidelity.md)).
- Files load whole: a BTC hour needs 2 GB.
- Simulated orders pay no priority fee; payers go first (DESIGN.md D7).

## Status and license

Version 0.4.1 ([ROADMAP.md](ROADMAP.md), [CHANGELOG.md](CHANGELOG.md)). Rust 1.85+. [Contributing](CONTRIBUTING.md).

Code: MIT or Apache-2.0. The fixture and `viewer/clip.json` are a modified extract of the Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441)), under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/); see [ATTRIBUTION.md](tests/fixtures/oxford/ATTRIBUTION.md). The fixture keeps numeric user ids; it is not anonymized. The node fixture comes from our own node, with pseudonymous addresses ([README](tests/fixtures/node/README.md)).
