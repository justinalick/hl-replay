# hl-replay (Python)

Execution simulator for Hyperliquid's order-by-order (L4) book: would my order have filled, when, and what was ahead of it? Python bindings for [hl-replay](https://github.com/justinalick/hl-replay); frames are Polars.

**Data:** the Oxford L4 dataset only (BTC, ETH, SOL, December 2025; Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; data [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441), CC BY 4.0), matched as Hyperliquid ran then: plain FIFO, no priority fees. No 2026 data yet. Every load is reconciled first; files that fail the checks raise instead of returning frames.

The package ships three minutes of BTC from that dataset (2025-12-01 00:00 UTC; what was changed is in `hl_replay/fixture/ATTRIBUTION.md`). `hl_replay.fixture_paths()` returns its three paths.

```python
import hl_replay

r = hl_replay.OxfordReplay(*hl_replay.fixture_paths(), coin="BTC")
# your own Oxford hour: hl_replay.OxfordReplay(diffs_path, statuses_path, trades_path, coin="ETH")
r.report                        # reconciliation counts
events = r.events()             # one row per book event: add, fill, resize, remove
top = r.top_of_book(depth=5)    # one row per block, top five levels after it
for chunk in r.blocks(depth=1, chunk_blocks=10_000):
    ...                         # stream long windows in chunks
```

## Simulate your own orders

Subclass `hl_replay.Strategy` and override `on_block` (and `on_start` to act before the first block). Each call gets a `Context`: `best_bid`, `best_ask`, `bid_size`, `ask_size`, `block`, `ts_ns`, the `fills` since the last call, `open` orders and `resting` ones (side, price, size left, size ahead in the queue). Act with `ctx.submit(side, px, sz, tif)`, `ctx.cancel(order_id)` and `ctx.modify(order_id, px, sz)`; every action lands `latency` blocks later.

```python
class Chase(hl_replay.Strategy):        # rest 0.001 BTC at the touch, follow the best bid
    def __init__(self):
        self.id = None

    def on_block(self, ctx):
        if self.id not in ctx.open:
            self.id = ctx.submit("bid", ctx.best_bid, 0.001, "alo")
        elif self.id in ctx.resting and ctx.resting[self.id][1] != ctx.best_bid:
            self.id = ctx.modify(self.id, ctx.best_bid, 0.001)

sim = r.simulate(Chase(), latency=2, maker_fee=0.00015, taker_fee=0.00045)
sim.fills    # Polars: order_id, block, ts_ns, side, px, sz, liquidity
sim.orders   # Polars: order_id, side, px, sz, tif, live_block, status, filled, replaces
sim.pnl      # position, cash, mark, inventory, gross, fees, net, maker/taker notional, fills
```

`simulate` also takes `cancel_timing="after_takers"` (the counterfactual to Hyperliquid's cancels-first rule) and `impact=True` (hypothetical orders take size from the book). Prices and sizes Hyperliquid would reject (tick, significant figures, $10 minimum) are rejected.

**Fill rates are an upper bound.** The queue counts only orders the data shows; resting orders that never traded or got cancelled in the window are invisible, so real queues were longer.

More: [usage](https://github.com/justinalick/hl-replay/blob/main/docs/usage.md), [changelog](https://github.com/justinalick/hl-replay/blob/main/CHANGELOG.md). The cancel-first study and the hftbacktest export are in the Rust crate.
