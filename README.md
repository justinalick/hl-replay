<img src="https://raw.githubusercontent.com/justinalick/hyperghost/main/docs/img/logo.svg" alt="" width="72" height="72" align="right">

# hyperghost

[![CI](https://github.com/justinalick/hyperghost/actions/workflows/ci.yml/badge.svg)](https://github.com/justinalick/hyperghost/actions/workflows/ci.yml)
[![PyPI](https://img.shields.io/pypi/v/hyperghost?label=pypi)](https://pypi.org/project/hyperghost/)
[![crates.io](https://img.shields.io/crates/v/hyperghost)](https://crates.io/crates/hyperghost)
[![docs.rs](https://img.shields.io/docsrs/hyperghost)](https://docs.rs/hyperghost)

**Would my order have filled on Hyperliquid, when, and how much was ahead of it?**

hyperghost rebuilds Hyperliquid's order-by-order (L4) book from a node's output or a public L4 dataset, checks it (against the node's own checkpoints where there are any), and fills hypothetical orders against the real flow with exact queue position and latency in blocks. Free and open: no node, vendor or account needed to start.

Docs and tutorials for researchers, bot builders and node operators: **[justinalick.github.io/hyperghost](https://justinalick.github.io/hyperghost/)**. Rust API: [docs.rs/hyperghost](https://docs.rs/hyperghost).

## Try it

```text
pip install hyperghost     # five minutes, no node: Python 3.9+, Linux, macOS or Windows, no Rust
```

```python
import hyperghost, polars as pl

r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())  # 12 min of SOL from a node, Dec 2026, ships with the package

class Bid(hyperghost.Strategy):  # rest 10 SOL 1 cent under the best bid, note the queue ahead of it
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

`latency` counts blocks that touch the coin (at least 1; [measure yours](https://justinalick.github.io/hyperghost/order-latency/)) from the decision to the order resting: `on_start` decides before the first block, so with `latency=2` the bid rests from the second. CI runs this from a clean wheel install and fails if the output changes. Every result carries `sim.assumptions` and `sim.caveats`, the limits that apply to it ([limits](https://justinalick.github.io/hyperghost/limits/)).

The same install gives the `hyperghost` command, tested from a clean install on Linux, macOS and Windows:

```text
hyperghost check  "$(python -c 'import hyperghost; print(hyperghost.node_fixture_dir())')"   # is this data safe to replay?
hyperghost --help                                                                           # extract, export hftbacktest, own-orders, live, ...
```

## Data

- **Bundled:** 12 minutes of SOL and of the HIP-3 market xyz:GOLD from our node (December 2026, addresses pseudonymized), and 3 minutes of Oxford BTC.
- **Free download, no account:** an hour of ten perps in July 2026 with priority fees (`hyperghost.data.fetch_july_2026`), or of BTC, ETH and SOL in December 2025 (`fetch_oxford`) ([data](https://justinalick.github.io/hyperghost/data/)).
- **Your node** ([record a window](https://justinalick.github.io/hyperghost/record-a-node-window/)): any perp or HIP-3 market, from its hourly files ([usage](https://justinalick.github.io/hyperghost/usage/#from-your-node)), live or after the fact ([live](https://justinalick.github.io/hyperghost/live/)), kept small with `hyperghost extract` ([extract](https://justinalick.github.io/hyperghost/extract/)).

## Evidence

| | |
|---|---|
| **Correct** | On the node fixture the replayed book equals the next checkpoint **exactly**: 11,939 orders, queue order in all 9,255 levels. Live on mainnet, two 24-hour runs matched **284 of 284** checkpoints, though neither was a clean pass ([what went wrong](https://justinalick.github.io/hyperghost/running-live/#the-two-days-on-mainnet)). Any mismatch stops the run ([correctness](https://justinalick.github.io/hyperghost/correctness/)). |
| **Fill model, held out** | **Not the share of your own fills it finds:** the test hides a real resting order, submits a copy, and compares fills, and hiding the order also deletes the trades that hit it. On [ten days of public 2026 data](https://justinalick.github.io/hyperghost/fidelity-july/) **68.0%** of the real fill notional in BTC, ETH and SOL could still be filled from what was left, and the copy got **64.1** points of it [95% CI 60.1, 68.1; single days 55.3 to 70.7], which is **94%** of what was there to find. Seven other perps: 56.8 [53.3, 60.4] of 57.7. Oxford data (2025): 61.2 [55.3, 67.1] of 67.6. An order you add deletes nothing, so for it these are floors ([why](https://justinalick.github.io/hyperghost/fidelity/#why-the-held-out-test-is-a-floor)). 17 of 82 M orders that never traded got a fill, [all explained](https://justinalick.github.io/hyperghost/fidelity-july/#the-17-false-fills). |
| **Fast** | **78 ns p50** per book update on an hour of Oxford BTC (18.7 M updates/s, best pass) and 181 ns on 2026 BTC from a node (7.6 M/s), on a shared cloud VM; no heap allocation in the replay ([benchmarks](https://justinalick.github.io/hyperghost/benchmarks/)). |
| **Deterministic** | Same replay digest on Linux x86 and macOS ARM. |

## Limits

- **One order's fills lean conservative, a ladder's don't.** Several orders open at once on one side can fill on the same traded size unless you pass `impact=True` ([limits](https://justinalick.github.io/hyperghost/limits/#no_reaction)). For one order, the queue ahead you cannot see makes size ahead a lower bound, and a simulated order is placed after its block's recorded post-only adds. That placement costs the copy 3.9 points on the July data and 6.4 on Oxford. The rest of the gap to 100% is the held-out test's own doing, not fills your order loses ([fidelity](https://justinalick.github.io/hyperghost/fidelity/#why-the-held-out-test-is-a-floor)).
- **Priority-fee orders are tested on one evening only:** 68.2% of real fill notional recovered for orders that paid to go ahead, 70.2% at their exact place ([fidelity-paid](https://justinalick.github.io/hyperghost/fidelity-paid/)).
- **Other traders don't react** to your orders (an opt-in first-order impact mode aside).
- Files load whole: an hour of BTC needs 2 GB.

## How it works

Rust core (`src/`), Python bindings (`python/`). Read the node's files and checkpoints ([`node.rs`](https://github.com/justinalick/hyperghost/blob/main/src/node.rs)), replay each block in Hyperliquid's order, post-only, then cancels, then takers, on an order-ID-keyed book with integer prices ([`replay.rs`](https://github.com/justinalick/hyperghost/blob/main/src/replay.rs), [`book.rs`](https://github.com/justinalick/hyperghost/blob/main/src/book.rs)), and stop unless the book equals the next checkpoint. The simulator ([`sim.rs`](https://github.com/justinalick/hyperghost/blob/main/src/sim.rs)) fills a hypothetical order when trades consume the queue ahead of it or cross its price. [Design](https://github.com/justinalick/hyperghost/blob/main/DESIGN.md), [how it is tested](https://justinalick.github.io/hyperghost/correctness/).

## More

What the matching rules are worth (cancel-first, queue value, latency), the execution tools, and how it works: [results and tools](https://justinalick.github.io/hyperghost/results/). Guides: [usage](https://justinalick.github.io/hyperghost/usage/), [check](https://justinalick.github.io/hyperghost/check/), [live](https://justinalick.github.io/hyperghost/live/), [websocket server](https://justinalick.github.io/hyperghost/server/), [running it as a service](https://justinalick.github.io/hyperghost/running-live/), [priority fees](https://justinalick.github.io/hyperghost/priority-fees/), [multi-market](https://justinalick.github.io/hyperghost/multi-market/), [hftbacktest export](https://justinalick.github.io/hyperghost/hftbacktest/). Every number we had to correct: [corrections](https://justinalick.github.io/hyperghost/corrections/). Rust: `cargo install --locked hyperghost` (Rust 1.87+) gives the same command, and `--features server` adds `serve`.

## Cite, status and license

Cite with [CITATION.cff](https://github.com/justinalick/hyperghost/blob/main/CITATION.cff). Version 0.13.0 ([CHANGELOG](https://github.com/justinalick/hyperghost/blob/main/CHANGELOG.md), [ROADMAP](https://github.com/justinalick/hyperghost/blob/main/ROADMAP.md), [contributing](https://github.com/justinalick/hyperghost/blob/main/CONTRIBUTING.md)).

Code: MIT or Apache-2.0. The Oxford fixture and `viewer/clip.json` are a modified extract of the Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441)), under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/); see [ATTRIBUTION.md](https://github.com/justinalick/hyperghost/blob/main/tests/fixtures/oxford/ATTRIBUTION.md). Node fixtures: our own node, addresses pseudonymized ([README](https://github.com/justinalick/hyperghost/blob/main/tests/fixtures/node/README.md)).
