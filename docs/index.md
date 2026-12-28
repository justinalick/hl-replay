# hyperghost

**Would my order have filled on Hyperliquid, when, and how much was ahead of it?**

![Animation: a simulated bid for 10 SOL joins a real queue behind 548.39 SOL and fills 24.7 seconds later](img/queue.svg)

hyperghost rebuilds Hyperliquid's order-by-order (L4) book from a node's output
or a public L4 dataset, checks it (against the node's own checkpoints where
there are any), and fills hypothetical orders against the real flow with exact
queue position and latency in blocks. It is free and open: you need no node,
vendor or account to start.

```text
pip install hyperghost     # Python 3.9+, Linux, macOS or Windows, no Rust
```

## Start with the tutorial for your task

| You are | You want | Start here |
|---|---|---|
| A researcher with Python and a laptop | A reproducible, citable result without a node | [Researcher tutorial](notebooks/01-researcher.ipynb) |
| A bot builder | To test a quoting strategy with realistic queue position and fees | [Bot builder tutorial](notebooks/02-bot-builder.ipynb) |
| A node operator | Answers from many hours of your own recordings | [Node operator tutorial](notebooks/03-node-operator.ipynb) |
| Anyone | Order lifetimes, cancel-to-fill, depth survival, markouts | [Metrics tutorial](notebooks/04-metrics.ipynb) |

Every tutorial runs on data that ships with the package, in Colab or on your
laptop (`pip install hyperghost jupyter`, then download the notebook from its
page). CI executes each one and fails if any output changes.

## Then

- **Write a strategy:** [the `Context` a strategy sees](extending.md#a-strategy),
  [baselines, a PnL split and held-out sweeps](kit.md),
  [break-even delay, luck and rolling retests](backtest.md),
  [outside prices and a hedge](outside-prices.md), [API reference](api.md).
- **Get more data:** [what exists without a node](data.md). Ten coins in
  July 2026, with priority fees, and three in December 2025 download in one
  call. Other dates and HIP-3 markets need your own node
  ([record a short window](record-a-node-window.md)).
- **Run it on your node:** [setup and checkpoints](usage.md#from-your-node),
  then [check](check.md), [extract](extract.md), [live books](live.md),
  [your own orders](own-orders.md) and the [hftbacktest export](hftbacktest.md).
  The `hyperghost` command comes with the pip install.
- **Judge it:** [correctness](correctness.md), [the fill model held out](fidelity.md),
  [benchmarks](benchmarks.md), [every number we had to correct](corrections.md).
- **Rust:** `cargo add hyperghost`; API on [docs.rs](https://docs.rs/hyperghost).
  The crate carries no data: take the fixtures from the pip package or a clone.

## What to keep in mind

- Every replayed book must match the node's checkpoint, or the run fails.
- Simulated fills lean conservative. The held-out test's 64.1% [60.1, 68.1] on
  BTC, ETH and SOL is **not the share of your own fills it finds**. The test hides
  a real order, which also deletes the trades that hit it. 68.0% of the real fill
  notional could still be filled from what was left, and the simulator got 94% of
  that. Seven other perps gave 56.8%. 17 of 82 million orders that never traded
  got a fill ([ten days of July 2026](fidelity-july.md)).
- That test compares orders one at a time. Several of yours open at once share
  what traded, each traded lot filling at most one of them
  ([limits](limits.md#no_reaction)).
- Other traders do not react to your simulated orders.
- Orders that pay priority fees are tested on two hours of one evening
  ([result](fidelity-paid.md)). See [limits](limits.md).
