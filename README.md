# hl-replay

[![CI](https://github.com/justinalick/hl-replay/actions/workflows/ci.yml/badge.svg)](https://github.com/justinalick/hl-replay/actions/workflows/ci.yml)

**Would my order have filled on Hyperliquid, when, and how much was ahead of it?**

hl-replay rebuilds Hyperliquid's order-by-order (L4) book from a node's output or the public Oxford L4 dataset, checks it against the node's own book checkpoints, and fills hypothetical orders against the real flow with exact queue position and latency in blocks. Free and open: no node, vendor or account needed to start.

Docs, tutorials and API reference: **[justinalick.github.io/hl-replay](https://justinalick.github.io/hl-replay/)**

## Try it

```text
pip install hl-replay     # five minutes, no node: Python 3.9+, Linux, macOS or Windows, no Rust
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

`latency` counts blocks that touch the coin (at least 1; [measure yours](docs/order-latency.md)) from the decision to the order resting: `on_start` decides before the first block, so with `latency=2` the bid rests from the second. CI runs this from a clean wheel install and fails if the output changes. Every result carries `sim.assumptions` and `sim.caveats`, the limits that apply to it ([limits](docs/limits.md)).

The same install gives the `hl-replay` command, tested from a clean install on Linux, macOS and Windows:

```text
hl-replay check  "$(python -c 'import hl_replay; print(hl_replay.node_fixture_dir())')"   # is this data safe to replay?
hl-replay --help                                                                           # extract, export hftbacktest, own-orders, live, ...
```

## Data

- **Bundled:** 12 minutes of SOL and of the HIP-3 market xyz:GOLD from our node (December 2026, addresses pseudonymized), and 3 minutes of Oxford BTC.
- **Free download:** any window of the Oxford L4 dataset (BTC, ETH, SOL, December 2025) with `hl_replay.data.fetch_oxford`, checked and with a manifest ([data](docs/data.md)).
- **Your node:** any perp or HIP-3 market, from its hourly files ([usage](docs/usage.md#from-your-node)), live or after the fact ([live](docs/live.md)), kept small with `hl-replay extract` ([extract](docs/extract.md)).

## Evidence

| | |
|---|---|
| **Correct** | On the node fixture the replayed book equals the next checkpoint **exactly**: 11,939 orders, queue order in all 9,255 levels. Live on mainnet for 4 hours it matched **23 of 23** checkpoints. Any mismatch stops the run ([correctness](docs/correctness.md)). |
| **Fill model, held out** | Hide a real resting order, submit a copy, compare fills: **61.2%** of real fill notional recovered [95% CI 55.3, 67.1] on Oxford data and **60.5%** [54.6, 65.6] on 2026 node data. It errs toward too few fills ([fidelity](docs/fidelity.md)). |
| **Fast** | **78 ns p50** per book update on an hour of Oxford BTC, **18.7 M updates/s**, no heap allocation in the replay ([benchmarks](docs/benchmarks.md)). |
| **Deterministic** | Same replay digest on Linux x86 and macOS ARM. |

## Limits

- **Fills lean conservative:** the queue ahead you cannot see makes size ahead a lower bound, and most of the 39% miss is flow the data cannot show ([fidelity](docs/fidelity.md)).
- **Priority-fee orders are untested.** They took 23.3% of maker fill notional in the node test, which cannot hold them out ([fidelity-node](docs/fidelity-node.md)).
- **Other traders don't react** to your orders (an opt-in first-order impact mode aside).
- Files load whole: an hour of BTC needs 2 GB.

## More

What the matching rules are worth (cancel-first, queue value, latency), the execution tools, and how it works: [results and tools](docs/results.md). Guides: [usage](docs/usage.md), [check](docs/check.md), [live](docs/live.md), [websocket server](docs/server.md), [priority fees](docs/priority-fees.md), [multi-market](docs/multi-market.md), [hftbacktest export](docs/hftbacktest.md). Every number we had to correct: [corrections](docs/corrections.md). Design: [DESIGN.md](DESIGN.md). Rust: `cargo install --locked hl-replay` (Rust 1.85+) gives the same command, and `--features server` adds `serve`.

## Cite, status and license

Cite with [CITATION.cff](CITATION.cff). Version 0.10.1 ([CHANGELOG](CHANGELOG.md), [ROADMAP](ROADMAP.md), [contributing](CONTRIBUTING.md)).

Code: MIT or Apache-2.0. The Oxford fixture and `viewer/clip.json` are a modified extract of the Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441)), under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/); see [ATTRIBUTION.md](tests/fixtures/oxford/ATTRIBUTION.md). Node fixtures: our own node, addresses pseudonymized ([README](tests/fixtures/node/README.md)).
