# Outside prices and hedging

Who it is for: someone who quotes on Hyperliquid from prices elsewhere, or hedges there, and wants a backtest of both legs. `hyperghost.outside` adds two things to a simulation: prices from outside the replayed market, each from the moment your machine had received it, and taker orders on a second market. The Hyperliquid leg is simulated exactly as [without them](kit.md).

If you need several venues with resting orders on each, [hftbacktest](https://github.com/nkaz001/hftbacktest) does that. It has no Hyperliquid block rules; [the export](hftbacktest.md) gives it our data.

## Example

Bring your own recording of the outside market: none is included. This example makes one up, a venue whose price is Hyperliquid's own, 300 ms ahead. That is a rigged signal, there to show the code: read nothing into the result.

```python
import polars as pl
import hyperghost
from hyperghost import outside

r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())

# Made up. Yours: one row per message, with the time you received it.
top = r.top_of_book()
venue = outside.Feed(pl.DataFrame({
    "exch_ns": top["ts_ns"] - 300_000_000,
    "bid": top["bid_px_0"], "ask": top["ask_px_0"],
    "bid_sz": top["bid_sz_0"], "ask_sz": top["ask_sz_0"],
}), delay_ms=8)


class QuoteAndHedge(hyperghost.Strategy):
    """Rest a bid and an ask, drop the one the outside price has moved
    against, and hedge every fill on the venue."""

    def __init__(self):
        self.side = {}

    def on_block(self, ctx):
        for oid, px, sz, liquidity in ctx.fills:
            ctx.hedge("venue", "sell" if self.side[oid] == "bid" else "buy", sz)
        price = ctx.feeds["venue"]                      # None before the first message
        if price is None or price.mid is None or price.age_ms > 1_000:
            for oid in ctx.open:
                ctx.cancel(oid)
            return
        want = {"bid": ctx.best_bid if price.mid > ctx.best_bid else None,
                "ask": ctx.best_ask if price.mid < ctx.best_ask else None}
        for oid, (side, px, left, ahead) in ctx.resting.items():
            if px != want[side]:
                ctx.cancel(oid)
        busy = {self.side[oid] for oid in ctx.open}
        for side, px in want.items():
            if px is not None and side not in busy:
                self.side[ctx.submit(side, px, 0.5)] = side


sim = outside.simulate(
    r, QuoteAndHedge(), {"venue": venue},
    hedges={"venue": outside.Hedge(delay_ms=8, fee=0.0004)},
    latency=6, maker_fee=0.00015)
print(sim.fills.height, "fills,", sim.hedges.height, "hedges")
print("position left:", round(sim.total["position"], 2))
print("net:", round(sim.total["net"], 2), "of which hedge fees", round(-sim.hedge_pnl["venue"]["fees"], 2))
```

```text
43 fills, 43 hedges
position left: 0.31
net: -0.58 of which hedge fees -0.41
```

The position left is a hedge that found too little size at the best quote. This strategy does not resend; yours should.

## The feed

`outside.Feed(frame)` takes a Polars frame with one row per message, times in ns since the Unix epoch.

| Column | Needed | Meaning |
|---|---|---|
| `recv_ns` | yes, or `exch_ns` and `delay_ms=` | When your machine received it |
| `exch_ns` | to hedge | When the venue stamped it |
| `bid`, `ask` | to hedge | Best quote; null for an empty side |
| `bid_sz`, `ask_sz` | no | Size there, in coins. Without them a hedge of any size fills |
| anything else | no | Your own signal, read as `ctx.feeds[name].column` |

Record `recv_ns` yourself, on the machine that runs the node, so that both files share one clock. A public archive with only the venue's times needs a guess, `delay_ms`; a constant is kinder than a real connection, which is slowest when prices move. For example, from a [Tardis `quotes` file](https://docs.tardis.dev/downloadable-csv-files/data-types#quotes) (times in µs; `local_timestamp` is when *their* recorder had it, not you):

```py
q = pl.read_csv("binance-futures_quotes_2026-12-16_SOLUSDT.csv.gz")
feed = outside.Feed(q.select(
    exch_ns=pl.col("timestamp") * 1_000, recv_ns=pl.col("local_timestamp") * 1_000,
    bid="bid_price", ask="ask_price", bid_sz="bid_amount", ask_sz="ask_amount"))
```

Another Hyperliquid market needs no conversion: `outside.Feed.from_replay(other)` takes its best bid and ask at every block, received when the node wrote the block. When passing consecutive windows, use a single market per feed. Node windows must meet at a common checkpoint. A delayed block holds up later blocks even across the boundary between files. Give different markets separate feed names.

Bad input raises: times not in ns, a bid above its ask, a median message received before it was sent, a feed whose first message came after the replay's last block. A feed that ended before the replay began is not refused: every block gets its last message, and `ctx.feeds[name].age_ms` and the caveat's longest silence say how old that is.

Clocks jitter, so a few messages can carry a `recv_ns` before their `exch_ns`. Those rows are moved to `exch_ns`, so that no strategy sees a quote before the venue stamped it. `feed.moved_rows` and `feed.moved_max_ms` say how many moved and by how much at most; `sim.assumptions["outside"]["feeds"][name]` and the `outside_prices` caveat repeat both. A large count means the clocks disagree: fix them before you trust the result.

## Time

A block's stamp is not when you have the block. In the bundled SOL recording the node wrote a block a median 245 ms after its stamp ([order-latency.md](order-latency.md#the-clock-trap)), and in 245 ms an outside price can move. So each block has two times:

- **`ctx.seen_ns`, when the strategy has the block.** By default the node's own write time, read from the diffs (`block_seen="node"`). Data without one, such as the Zenodo datasets, needs `block_seen=<ms after the stamp>`. Hedges leave at this time. It is never before the block's stamp: a block the node wrote earlier than that, by its clock, counts as seen at the stamp (`sim.assumptions["outside"]["blocks_moved"]` counts them), and a node whose median block is written before its stamp is refused, as a feed with such a clock is.
- **`ctx.prices_ns`, the latest an outside price or a hedge's answer can have been received.** Usually the same. It is earlier when `latency` is too short: an order that lands before the node had written the block it reacts to can't have used a price from in between. The cut is the stamp of the block the order lands in, less `order_ms`, the least time an order needs to get there (0 by default).

`sim.assumptions["outside"]["blocks_capped"]` counts the blocks where the cut applied. On the SOL recording that is nearly all of them at `latency=1` and a third at 4. If it is large, `latency` is wrong for your node; the cut keeps later outside prices out but does not make the Hyperliquid book any older.

With [random delays](random-delays.md) (`latency=Delays(...)`) no order knows its own delay in advance, so the cut assumes the shortest one that can be drawn. If the orders pay `taker_rate_bps`, it assumes they land in the next block. Across windows (`simulate_segments`), the last `latency` blocks of a window are cut at its last stamp. All three err toward older prices.

## Hedges

`ctx.hedge(name, "buy" or "sell", size)` sends a taker order to a feed's venue, with the terms in `hedges={name: Hedge(delay_ms, fee)}`:

- It arrives `delay_ms` after `ctx.seen_ns` and fills at the best quote in force then, by `exch_ns`.
- It gets at most the size shown, less what your earlier hedges took from the same message. The rest is not filled; send another.
- The answer comes back `delay_ms` later. The strategy gets it in `ctx.hedge_fills` at the first block whose `ctx.prices_ns` is not before that, because a fill price is an outside price too. Until then the order is in `ctx.hedge_pending` and not yet in `ctx.hedge_position`, so count both before you hedge again.
- Hedge with the `ctx` of the call you are in. One kept from an earlier call is refused, because its order would leave at that call's time.
- If the last quote is older than `max_quote_age_ms` (5 s by default), the recording has a hole: the hedge does not fill, with status `no_quote`.
- On a Hyperliquid market (`Feed.from_replay`) it fills at the worse of the quotes before and after the block it lands in, since the data does not say where in the block it would run. Its answer is not known before the node had written that block, however short `delay_ms` is.

The result is an ordinary `Simulation` with three more fields. `sim.pnl` stays the Hyperliquid leg.

- `sim.hedges`: one row per hedge, with `status` `filled`, `partial`, `missed` (nothing left at the touch) or `no_quote`, the price, the fee, and when it was sent, arrived and was known.
- `sim.hedge_pnl[name]`: position, cash, fees and net of that leg, marked at its last mid.
- `sim.total`: position, gross, fees and net of both legs. `None` if a leg has an open position and no price to mark it.

## Limits

- **Hedge fills are not checked against real ones,** and mostly err kind: constant delay, no price impact, size back as soon as the feed updates ([limits.md](limits.md#hedge_at_the_touch)).
- **Clocks are taken on trust.** If the feed's clock ran behind the node's, prices show up too early and nothing here can tell.
- **Taker hedges only.** No resting orders on the second market, nothing beyond the best quote.
- **One currency.** USDC and USDT are added as equal. Funding, margin and transfers are left out.
- **One call per Hyperliquid block that touches the coin.** An outside move between two blocks is acted on at the next one.
- `kit.sweep` can't pass feeds yet: loop over your variants, and keep test hours out of the choice ([kit.md](kit.md#sweeps)).
- **[`hyperghost.backtest`](backtest.md) sees the Hyperliquid leg only.** Its intervals, break-even delay and funding read `sim.pnl` and `sim.fills`, not the hedges.
