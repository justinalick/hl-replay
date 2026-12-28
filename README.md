<img src="https://raw.githubusercontent.com/justinalick/hyperghost/main/docs/img/logo.svg" alt="" width="72" align="right">

# hyperghost · Hyperliquid L4 replay and backtesting

[![CI](https://github.com/justinalick/hyperghost/actions/workflows/ci.yml/badge.svg)](https://github.com/justinalick/hyperghost/actions/workflows/ci.yml)
[![PyPI](https://img.shields.io/pypi/v/hyperghost?label=pypi)](https://pypi.org/project/hyperghost/)
[![crates.io](https://img.shields.io/crates/v/hyperghost)](https://crates.io/crates/hyperghost)
[![docs.rs](https://img.shields.io/docsrs/hyperghost)](https://docs.rs/hyperghost)

**Would your order have filled?** Replay Hyperliquid’s order book in Rust or Python. Measure queue position, simulate fills and vary latency in blocks.

**[▶ Replay one minute of BTC](https://justinalick.github.io/hyperghost/viewer/)** · [Run Python below](#try-it) · [Test latency sensitivity](https://justinalick.github.io/hyperghost/backtest/) · [Follow a node](https://justinalick.github.io/hyperghost/live/)

In the browser, step through a block. Watch quotes disappear before takers trade. The clip uses recorded Oxford data. No install or account required.

## Try it

```text
pip install hyperghost
```

Python 3.9+ on Linux, macOS or Windows. The wheel includes the recording.

```python
import hyperghost

# 12 minutes of SOL recorded from a node, shipped with the package
replay = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())

class Bid(hyperghost.Strategy):
    ahead = None

    def on_start(self, ctx):  # bid for 10 SOL, one cent under the best bid
        ctx.submit("bid", round(ctx.best_bid - 0.01, 3), 10, "alo")

    def on_block(self, ctx):  # once it rests, note the queue ahead of it
        if self.ahead is None and 0 in ctx.resting:
            self.ahead = ctx.resting[0][3]

bid = Bid()
fills = replay.simulate(bid, latency=2).fills
size, price, block = fills["sz"].sum(), fills["px"][0], fills["height"][0]
print(f"{bid.ahead} SOL ahead at entry")
print(f"filled {size:.2f} SOL at {price} in block {block}")
```

```text
548.39 SOL ahead at entry
filled 10.00 SOL at 53.862 in block 1260150340
```

`latency` is the number of blocks from decision to resting order ([measure yours](https://justinalick.github.io/hyperghost/order-latency/)). Every result lists the limits that apply to it in `sim.caveats`, where `sim` is what `simulate` returns.

The install also gives a `hyperghost` command that checks data, extracts markets, follows a live node and exports to hftbacktest: `hyperghost --help`.

## Evidence

| | |
|---|---|
| **The book is right** | Replayed from one node checkpoint to the next, all **11,939 orders** match, in exact queue order at all 9,255 price levels. Any mismatch stops the run. [How it is tested](https://justinalick.github.io/hyperghost/correctness/) |
| **The fills are close to real ones** | Hide a real resting order, submit a copy, compare fills. The copy got **64%** of the real fills by value, where **68%** was the most it could find: hiding an order also deletes the trades that hit it. Ten days of BTC, ETH and SOL, July 2026. [Results, intervals and seven other coins](https://justinalick.github.io/hyperghost/fidelity-july/) |
| **Replay only** | **78 ns** per book update at the median, 327 ns at p99, on an hour of BTC (Oxford data, shared cloud VM). Excludes live feed delay. [Benchmarks](https://justinalick.github.io/hyperghost/benchmarks/) |
| **It answers real questions** | Hyperliquid cancels quotes before takers trade. Without that rule, **10.4%** of maker volume would move to quotes their owners had canceled, and at most 0.9% would be added. [Study of 681 coin-hours, December 2025](https://justinalick.github.io/hyperghost/cancel-first/) |

## Data

- **Bundled:** 12 minutes each of SOL and the HIP-3 market xyz:GOLD from our node (December 2026, addresses pseudonymized), and 3 minutes of BTC from the Oxford dataset.
- **Free download, no account:** ten perps in July 2026, or BTC, ETH and SOL in December 2025, an hour at a time ([data guide](https://justinalick.github.io/hyperghost/data/)).
- **Your own node:** any perp or HIP-3 market, recorded or live ([record a window](https://justinalick.github.io/hyperghost/record-a-node-window/), [follow it live](https://justinalick.github.io/hyperghost/live/)).

## Limits

- **One order's fills lean low.** The simulator places your order behind the post-only orders recorded in its block. The reverse is rare: 17 of 82 million real orders that never traded got a fill in the test ([why](https://justinalick.github.io/hyperghost/fidelity-july/#the-17-false-fills)).
- **Takers can overfill.** Several resting orders share what traded, but two that take can take the same size, unless you pass `impact=True`.
- **Nobody reacts to your orders.** The recorded flow stays as it was.
- **Priority fees are tested on one evening only** ([results](https://justinalick.github.io/hyperghost/fidelity-paid/)).
- **Two 24-hour live runs** matched all 284 checkpoints, but neither was a clean pass ([what went wrong](https://justinalick.github.io/hyperghost/running-live/#the-two-days-on-mainnet)).
- **Files load whole:** an hour of BTC needs 2 GB of memory.

[Every limit](https://justinalick.github.io/hyperghost/limits/) and [every number we had to correct](https://justinalick.github.io/hyperghost/corrections/).

## Documentation

[Guides and notebooks](https://justinalick.github.io/hyperghost/) · [Rust API](https://docs.rs/hyperghost) · [Design](https://github.com/justinalick/hyperghost/blob/main/DESIGN.md) · [Studies](https://justinalick.github.io/hyperghost/results/)

Rust 1.87+ · `cargo install --locked hyperghost`

## Cite and license

Cite with [CITATION.cff](https://github.com/justinalick/hyperghost/blob/main/CITATION.cff). See also the [changelog](https://github.com/justinalick/hyperghost/blob/main/CHANGELOG.md), [roadmap](https://github.com/justinalick/hyperghost/blob/main/ROADMAP.md) and [contributing guide](https://github.com/justinalick/hyperghost/blob/main/CONTRIBUTING.md).

Code: MIT or Apache-2.0. The Oxford fixture and `viewer/clip.json` are a modified extract of the Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441)), under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/); see [ATTRIBUTION.md](https://github.com/justinalick/hyperghost/blob/main/tests/fixtures/oxford/ATTRIBUTION.md). The bundled outcome models (`hyperghost odds`) are fitted on D. Zhai's Hyperliquid Level-4 dataset ([doi:10.5281/zenodo.24563234](https://doi.org/10.5281/zenodo.24563234)), CC BY 4.0. Node fixtures: our own node, addresses pseudonymized ([README](https://github.com/justinalick/hyperghost/blob/main/tests/fixtures/node/README.md)).
