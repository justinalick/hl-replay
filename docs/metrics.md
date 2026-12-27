# Microstructure metrics

Who it is for: a researcher who wants standard order-book statistics from Hyperliquid's L4 data, the same way every time, with a definition they can cite. What they do today: write their own pass over `events()`, each a little different. What it does not do: label wallets (the frames carry no address, and nothing here can add one), or say why traders behave as they do.

```python
import hyperghost
from hyperghost import metrics

r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths("xyz:GOLD"))   # bundled, with order statuses
metrics.order_lifetimes(r)
metrics.cancel_to_fill(r)
metrics.depth_survival(r, blocks=20, every=100)
metrics.queue_fill_curve(r, horizon_ms=5000, bins=4)
metrics.markouts(r, horizons_ms=[1000, 10000])
```

Every function returns a tidy Polars frame (one row per observation), reads only the replay's events, top of book and seed book, and runs in about a second on a 12-minute fixture. Each has a hand-computed test on a nine-event tape in `python/tests/test_metrics.py`. The metrics rebuild the book from the seed and the events, and a test checks that it equals the replay's own book at the end, queue order included.

| Metric | Definition | Limit |
|---|---|---|
| `order_lifetimes` | One row per order added in the window: added and ended time, `lifetime_ms`, how it ended (`fill`, `cancel`, `system_cancel`, `unknown`, `open`) and the size it traded | Seed orders are left out (their start is not in the data), so long-lived orders are under-represented; `open` rows are right-censored, keep them in a survival estimate. Without order statuses every cancel is `unknown` |
| `cancel_to_fill` | Per side: orders removed by their owner (or for an unknown reason) ÷ orders that traded at least once | Counts orders, not size. A modify counts as a cancel and an add. Without statuses, exchange removals are counted as cancels: an upper bound |
| `depth_survival` | For every `every`-th block and side: size on the best `levels` levels, and how much of that size, order by order, still rests `blocks` blocks later; `share` = surviving ÷ depth | An order cancelled and re-placed at the same price counts as gone. Blocks are those that touch the coin, so N blocks is a varying span of time |
| `queue_fill_curve` | Orders added at least `horizon_ms` before the end, put in `bins` equal-count groups by the size ahead of them when they joined (orders with the same size ahead always share a group, so groups can differ in count and be fewer than `bins`); the share of each group that traded within `horizon_ms` | Real orders: one cancelled a moment after its add never had a chance, which lowers every bin. An order that paid for post-only priority sits where the node placed it, so its small queue was bought |
| `markouts` | For each fill and horizon: the resting order's gain, s × (mid after − px) ÷ px × 10,000 bp (s = +1 for a bid), with the mid at the last block at or before the horizon | The mid is the replayed book's, already moved by the block's takers, so short horizons include the trade's own impact. Maker side only: the taker's markout is the negative |

On the xyz:GOLD fixture (12 minutes, HIP-3), orders are cancelled hundreds of times for every one that trades (`cancel_to_fill` about 540 on the bid and 230 on the ask), and an order that joins a level with more than about 10 units ahead of it almost never trades within 5 seconds. Twelve minutes of one thin market show how to use the metrics; they are not estimates.

For counterfactual questions (would my order have filled?), use the simulator (`simulate`, [kit.md](kit.md)); these metrics describe what the real orders did.
