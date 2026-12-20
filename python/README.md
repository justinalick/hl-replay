# hl-replay (Python)

Execution simulator for Hyperliquid's order-by-order (L4) book: would my order have filled, when, and what was ahead of it? Python bindings for [hl-replay](https://github.com/justinalick/hl-replay); frames are Polars.

**Data:** your own Hyperliquid node's files (any perp, current rules, priority placements included), checked block by block against the node's own L4 checkpoints; or the Oxford L4 dataset (BTC, ETH, SOL, December 2025; Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; data [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441), CC BY 4.0), matched as Hyperliquid ran then. Every load is reconciled first; files that fail the checks raise instead of returning frames.

Two fixtures ship with the package. `hl_replay.node_fixture_paths()` gives 10,000 blocks of SOL from our own node (2026-12-16, addresses replaced by pseudonyms; see `hl_replay/fixture/node/README.md`). `hl_replay.fixture_paths()` gives three minutes of Oxford BTC (2025-12-01; see `hl_replay/fixture/ATTRIBUTION.md`).

```python
import hl_replay

r = hl_replay.NodeReplay(**hl_replay.node_fixture_paths())
# your node: hl_replay.NodeReplay.from_node_dir("~/hl/data", "checkpoints/", "SOL", 2, from_block=..., to_block=...)
# Oxford: hl_replay.OxfordReplay(*hl_replay.fixture_paths(), coin="BTC")
r.report                        # reconciliation counts
events = r.events()             # one row per book event: add, fill, resize, remove
top = r.top_of_book(depth=5)    # one row per block, top five levels after it
for chunk in r.blocks(depth=1, chunk_blocks=10_000):
    ...                         # stream long windows in chunks
book = r.book_at(block=1_260_155_000)  # every resting order after that block, queue place and size ahead
l2 = r.l2_at(10, block=1_260_155_000)  # top ten levels per side
r.save_l4("sol_1260155000.json", "SOL", block=1_260_155_000)  # node checkpoint layout: seeds a later replay
```

Your node must run with `--write-raw-book-diffs --write-fills --batch-by-block` (and `--write-order-statuses` for exact order types); checkpoints come from `hl-node compute-l4-snapshots` or the info server. Setup and every argument: [usage](https://github.com/justinalick/hl-replay/blob/main/docs/usage.md#from-your-node).

## Simulate your own orders

Subclass `hl_replay.Strategy` and override `on_block` (and `on_start` to act before the first block). Each call gets a `Context`: `best_bid`, `best_ask`, `bid_size`, `ask_size`, `block`, `ts_ns`, the `fills` since the last call, `open` orders and `resting` ones (side, price, size left, size ahead in the queue). Act with `ctx.submit(side, px, sz, tif)`, `ctx.cancel(order_id)` and `ctx.modify(order_id, px, sz)`; every action lands `latency` blocks later.

```python
class Chase(hl_replay.Strategy):        # rest 1 SOL at the touch, follow the best bid
    def __init__(self):
        self.id = None

    def on_block(self, ctx):
        if self.id not in ctx.open:
            self.id = ctx.submit("bid", ctx.best_bid, 1, "alo")
        elif self.id in ctx.resting and ctx.resting[self.id][1] != ctx.best_bid:
            self.id = ctx.modify(self.id, ctx.best_bid, 1)

sim = r.simulate(Chase(), latency=2, maker_fee=0.00015, taker_fee=0.00045, risk=True)
sim.fills    # Polars: order_id, block, height, ts_ns, side, px, sz, liquidity
             # block counts only blocks that touch the coin; height is the chain height (node data)
sim.orders   # Polars: order_id, side, px, sz, tif, live_block, status, filled, replaces
sim.pnl      # position, cash, mark, inventory, gross, fees, net, maker/taker notional, fills
assert sim.risk["final_net"] == sim.pnl["net"]
print(sim.risk["peak_abs_position"], sim.risk["max_drawdown"])
```

With `risk=True`, peak inventory is measured in coins after each fill. Drawdown measures the largest drop in net P&L in quote currency from the initial zero or a previous block-end high. If an open position lacks a midpoint at any block end, `max_drawdown` is `None`. Check `sim.risk["unmarked_blocks"]` for gaps.

`simulate` also takes `cancel_timing="after_takers"` (the counterfactual to Hyperliquid's cancels-first rule) and `impact=True` (hypothetical orders take size from the book). Prices and sizes Hyperliquid would reject (tick, significant figures, $10 minimum) are rejected.

**On Oxford data fill rates are an upper bound.** The queue counts only orders the data shows; resting orders that never traded or got cancelled in the window are invisible, so real queues were longer. Node checkpoints list every resting order. Simulated orders pay no priority fee: on 2026 data they trade after the block's real takers, and fee-paying adds can jump a resting order for 400 ms.

**Check the simulator on your own orders:** `r.own_orders(users=[your_address])` (or `orders=` an API export, `oids=`, and `sent=` your send times) replays each of your orders as a twin with the real order hidden and compares its fills with yours at latency 1 to 6 blocks: `.summary`, `.orders`, `.best_k`. [How to read it](https://github.com/justinalick/hl-replay/blob/main/docs/own-orders.md).

More: [usage](https://github.com/justinalick/hl-replay/blob/main/docs/usage.md), [changelog](https://github.com/justinalick/hl-replay/blob/main/CHANGELOG.md). Export to hftbacktest: `hl_replay.export_hftbacktest(...)` or `save_hftbacktest(path)` on a replay ([guide](https://github.com/justinalick/hl-replay/blob/main/docs/hftbacktest.md)). The cancel-first study is in the Rust crate.
