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
laptop. CI executes each one and fails if any output changes.

## What to keep in mind

- Every replayed book must match the node's checkpoint, or the run fails.
- Simulated fills lean conservative: measured USD fill recall is 60.5% for
  BTC, ETH and SOL ([fidelity on node data](fidelity-node-results.md)).
- Other traders do not react to your simulated orders.
- Orders that pay priority fees are untested. See [limits](limits.md).
