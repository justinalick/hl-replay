<img src="https://raw.githubusercontent.com/justinalick/hyperghost/main/docs/img/logo.svg" alt="" width="72" align="right">

# hyperghost (Python)

Execution simulator for Hyperliquid's order-by-order (L4) book: would my order have filled, when, and what was ahead of it? Python bindings for [hyperghost](https://github.com/justinalick/hyperghost); frames are Polars.

**Docs: [justinalick.github.io/hyperghost](https://justinalick.github.io/hyperghost/)**, with tutorials that run on the bundled data for [researchers](https://justinalick.github.io/hyperghost/notebooks/01-researcher/), [bot builders](https://justinalick.github.io/hyperghost/notebooks/02-bot-builder/) and [node operators](https://justinalick.github.io/hyperghost/notebooks/03-node-operator/), a [strategy research kit](https://justinalick.github.io/hyperghost/kit/) (`hyperghost.kit`: baselines, a PnL split, held-out sweeps) and [microstructure metrics](https://justinalick.github.io/hyperghost/metrics/) (`hyperghost.metrics`).

**Data:** your own Hyperliquid node's files (any perp, current rules, priority placements included), checked block by block against the node's own L4 checkpoints; or, with no node, ten perps in July 2026 (D. Zhai, [doi:10.5281/zenodo.24563234](https://doi.org/10.5281/zenodo.24563234), CC BY 4.0) or the Oxford L4 dataset (BTC, ETH, SOL, December 2025; Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; data [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441), CC BY 4.0), matched as Hyperliquid ran then. Every load is reconciled first; files that fail the checks raise instead of returning frames.

Three fixtures ship with the package. `hyperghost.node_fixture_paths()` gives 10,000 blocks of SOL from our own node (2026-12-16, addresses replaced by pseudonyms; see `hyperghost/fixture/node/README.md`), and `hyperghost.node_fixture_paths("xyz:GOLD")` 10,000 blocks of a HIP-3 perp with order statuses (2026-12-17; see `hyperghost/fixture/node_hip3/README.md`). `hyperghost.fixture_paths()` gives three minutes of Oxford BTC (2025-12-01; see `hyperghost/fixture/ATTRIBUTION.md`). For more without a node, `hyperghost.data.coverage()` lists what public data exists and `hyperghost.data.fetch_oxford(coin, start, minutes=..., dest=...)` fetches a window of the Oxford dataset (BTC, ETH, SOL, December 2025) for `OxfordReplay`, and `hyperghost.data.fetch_july_2026(coin, start, dest=...)` an hour of ten perps in July 2026; any other 2026 data needs your own node ([data guide](https://justinalick.github.io/hyperghost/data/)).

```python
import hyperghost

r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
# your node: hyperghost.NodeReplay.from_node_dir("~/hl/data", "checkpoints/", "SOL", 2, from_block=..., to_block=...)
# Oxford: hyperghost.OxfordReplay(*hyperghost.fixture_paths(), coin="BTC")
r.report                        # reconciliation counts
events = r.events()             # one row per book event: add, fill, resize, remove
top = r.top_of_book(depth=5)    # one row per block, top five levels after it
for chunk in r.blocks(depth=1, chunk_blocks=10_000):
    ...                         # stream long windows in chunks
book = r.book_at(block=1_260_155_000)  # every resting order after that block, queue place and size ahead
l2 = r.l2_at(10, block=1_260_155_000)  # top ten levels per side
r.save_l4("sol_1260155000.json", "SOL", block=1_260_155_000)  # node checkpoint layout: seeds a later replay
```

**The command line comes with the wheel**: `hyperghost check <dir>` lists the windows of your data that are safe to replay, `hyperghost extract` keeps only the coins and blocks you replay, `hyperghost export hftbacktest` writes L3 feeds, and `hyperghost --help` lists the rest. No Rust is needed; `serve` alone needs `cargo install --locked hyperghost --features server`. From Python, `hyperghost.cli.main(["check", path])` returns the exit status.

Your node must run with `--write-raw-book-diffs --write-fills --batch-by-block` (and `--write-order-statuses` for exact order types); checkpoints come from `hl-node compute-l4-snapshots` or the info server. Setup and every argument: [usage](https://justinalick.github.io/hyperghost/usage/#from-your-node).

## Simulate your own orders

Subclass `hyperghost.Strategy` and override `on_block` (and `on_start` to act before the first block). Each call gets a `Context`: `best_bid`, `best_ask`, `bid_size`, `ask_size`, `block`, `ts_ns`, the `fills` since the last call, `open` orders and `resting` ones (side, price, size left, size ahead in the queue). Act with `ctx.submit(side, px, sz, tif)`, `ctx.cancel(order_id)` and `ctx.modify(order_id, px, sz)`; every action lands `latency` blocks later (at least 1; an order from `on_start`, which runs before the first block, rests from block `latency`).

```python
class Chase(hyperghost.Strategy):        # rest 1 SOL at the touch, follow the best bid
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
sim.assumptions  # JSON-safe: source, market, window, what was verified, options, priority inputs
sim.caveats      # [{"code", "text", "doc"}]: the model's limits that apply to this result
```

With `risk=True`, peak inventory is measured in coins after each fill. Drawdown measures the largest drop in net P&L in quote currency from the initial zero or a previous block-end high. If an open position lacks a midpoint at any block end, `max_drawdown` is `None`. Check `sim.risk["unmarked_blocks"]` for gaps.

`simulate` also takes `cancel_timing="after_takers"` (the counterfactual to Hyperliquid's cancels-first rule) and `impact=True` (hypothetical takers also take size from the book). Prices and sizes Hyperliquid would reject (tick, significant figures, $10 minimum) are rejected.

**One order's predicted fills err low.** The held-out test hides a real resting order and submits a copy. The copy got 64.1% of the real maker fill notional on ten days of July 2026 (BTC, ETH and SOL, [results](https://justinalick.github.io/hyperghost/fidelity-july/); 56.8% in seven other perps) and 61.2% on Oxford data. That is **not the share of your own fills it finds**: hiding the order also deletes the trades that hit it, and of what was left to find the copy got 94% and 91% ([fidelity](https://justinalick.github.io/hyperghost/fidelity/)). Several orders open at once share what traded, each traded lot filling at most one of them; `flow="per_order"` fills each on its own. An Oxford window starts with only the resting orders some event in it touches, so the size ahead it reports is a lower bound; that changed no resting order's predicted fills (0 of 1,155,257), but can matter for hypothetical takers and post-only rejection. The seed is also chosen by the future: every seed order is touched at least once in the window, so the book and queue a strategy sees reflect later events. Node checkpoints list every resting order: use node data for strategy research. Simulated orders pay no priority fee unless you pass `alo_rates`: from 2026-04-13 they trade after the block's real takers when one paid, and fee-paying adds can jump a resting order for 400 ms. With `alo_rates` (from `read_replica`) and `alo_rate_bps` above zero, each new post-only order that rests pays that rate at placement, filled or not ([priority fees](https://justinalick.github.io/hyperghost/priority-fees/)).

**Results carry their evidence.** `sim.assumptions` is a JSON-safe dict of what the result rests on: `source` and `loader`, `market`, the simulated `window` (blocks, first and last height and time), `verification` (node checkpoints compared and their range, or Oxford's cross-stream reconciliation; its `input_counts` are the loader's `report`, which describe the input files, not the window), the effective `options` (latency in blocks, `cancel_timing`, `flow`, `impact`, `risk`, fees) and `priority` inputs (whether the window is after the fee launch, whether `alo_rates` were given and the rate you paid), plus `hyperghost_version`. `sim.caveats` lists the limits that apply, each `{"code", "text", "doc"}`, derived from `assumptions` alone; [limits.md](https://justinalick.github.io/hyperghost/limits/) explains every code. Export them with your fills.

**Check the simulator on your own orders:** `r.own_orders(users=[your_address])` (or `orders=` an API export, `oids=`, and `sent=` your send times) replays each of your orders as a twin with the real order hidden and compares its fills with yours at latency 1 to 6 blocks: `.summary`, `.orders`, `.best_k`. [How to read it](https://justinalick.github.io/hyperghost/own-orders/).

**Measure your latency instead of assuming it:** `hyperghost.order_latency(diff_files, "SOL", "orders.csv")` takes your send times and your node's book diffs and returns how many blocks your orders took to land, counted from the last block your node had written, with `sim_latency` (p50, p90) to pass to `simulate(latency=...)`. It trusts your clock; [limits](https://justinalick.github.io/hyperghost/order-latency/).

**Many hours with the memory of one:** `hyperghost.simulate_segments(windows, strategy, ...)` runs one strategy across consecutive verified checkpoint intervals (`NodeReplay.segments_from_node_dir`, `NodeReplay.segments_from_archive`), with only one interval's events in memory, and gives the same result as one `simulate` over them all. A gap between intervals raises and names the missing blocks ([usage](https://justinalick.github.io/hyperghost/usage/#many-hours-with-the-memory-of-one)).

More: [usage](https://justinalick.github.io/hyperghost/usage/), [changelog](https://github.com/justinalick/hyperghost/blob/main/CHANGELOG.md). Export to hftbacktest: `hyperghost.export_hftbacktest(...)` or `save_hftbacktest(path)` on a replay ([guide](https://justinalick.github.io/hyperghost/hftbacktest/)). The cancel-first study is in the Rust crate.
