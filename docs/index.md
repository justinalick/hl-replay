# hl-replay

**Would my order have filled on Hyperliquid, when, and how much was ahead of it?**

hl-replay rebuilds Hyperliquid's order-by-order (L4) book from a node's output
or the public Oxford L4 dataset, checks it against the node's own book
checkpoints, and fills hypothetical orders against the real flow with exact
queue position and latency in blocks. It is free and open: you need no node,
vendor or account to start.

```text
pip install hl-replay     # Python 3.9+, Linux, macOS or Windows, no Rust
```

## Start with the tutorial for your task

| You are | You want | Start here |
|---|---|---|
| A researcher with Python and a laptop | A reproducible, citable result without a node | [Researcher tutorial](notebooks/01-researcher.ipynb) |
| A bot builder | To test a quoting strategy with realistic queue position and fees | [Bot builder tutorial](notebooks/02-bot-builder.ipynb) |
| A node operator | Answers from many hours of your own recordings | [Node operator tutorial](notebooks/03-node-operator.ipynb) |
| Anyone | Order lifetimes, cancel-to-fill, depth survival, markouts | [Metrics tutorial](notebooks/04-metrics.ipynb) |

Every tutorial runs on data that ships with the package, in Colab or on your
laptop (`pip install hl-replay jupyter`, then download the notebook from its
page). CI executes each one and fails if any output changes.

## Then

- **Write a strategy:** [the `Context` a strategy sees](extending.md#a-strategy),
  [baselines, a PnL split and held-out sweeps](kit.md), [API reference](api.md).
- **Get more data:** [what exists without a node](data.md). December 2025
  (Oxford) downloads today. hl-replay
  distributes no [2026 dataset](dataset.md) and does not read the public one of
  July 2026 yet, so 2026 beyond the two bundled 12-minute fixtures needs your own node ([record a short window](record-a-node-window.md)).
- **Run it on your node:** [setup and checkpoints](usage.md#from-your-node),
  then [check](check.md), [extract](extract.md), [live books](live.md),
  [your own orders](own-orders.md) and the [hftbacktest export](hftbacktest.md).
  The `hl-replay` command comes with the pip install.
- **Judge it:** [correctness](correctness.md), [the fill model held out](fidelity.md),
  [benchmarks](benchmarks.md), [every number we had to correct](corrections.md).
- **Rust:** `cargo add hl-replay`; API on [docs.rs](https://docs.rs/hl-replay).
  The crate carries no data: take the fixtures from the pip package or a clone.

## What to keep in mind

- Every replayed book must match the node's checkpoint, or the run fails.
- Simulated fills lean conservative. The held-out test's 60.5% [54.6, 65.6] on
  BTC, ETH and SOL is **not the share of your own fills it finds**. The test hides
  a real order, which also deletes the trades that hit it. 63.7% of the real fill
  notional could still be filled from what was left, and the simulator got 95% of
  that. No order that never traded got a fill
  ([fidelity on node data](fidelity-node.md#where-the-missing-395-points-go)).
- That holds for one order at a time. Several open at once on one side can fill
  on the same traded size, so pass `impact=True` for a ladder
  ([limits](limits.md#no_reaction)).
- Other traders do not react to your simulated orders.
- Orders that pay priority fees are tested on two hours of one evening
  ([result](fidelity-paid.md)). See [limits](limits.md).
