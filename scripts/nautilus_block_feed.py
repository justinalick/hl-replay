#!/usr/bin/env python3
"""Feed Hyperliquid blocks to NautilusTrader so an IOC loses to a cancel in its block.

NautilusTrader applies a data row, then releases the commands that are due. If
each book change is its own row, an IOC that lands in block N trades after the
block's first change, before the block's cancels. This script sends the same IOC
orders over 12 minutes of real SOL blocks (bundled with hyperghost) in three feeds:

    single   one row per book change
    batched  one row per block: the IOC runs after the whole block
    split    two rows per block, cut before the trades of the block's last sorted
             run: the IOC runs after the cancels and ahead of those trades

    pip install hyperghost==0.14.0 nautilus_trader==2.0.0rc12
    python scripts/nautilus_block_feed.py

Every 20th block an order to buy 1 SOL at the best ask is sent, to land in the
next block that touches SOL. Not a strategy, only a probe. Needs Python 3.12+.
"""

from bisect import bisect_right
from decimal import Decimal

import hyperghost
from nautilus_trader.backtest import BacktestEngine
from nautilus_trader.config import BacktestEngineConfig
from nautilus_trader.execution import LatencyModel, MakerTakerFeeModel
from nautilus_trader.model import (
    AccountType, BookAction, BookOrder, BookType, CryptoPerpetual, Currency,
    InstrumentId, Money, OmsType, OrderBookDelta, OrderBookDeltas, OrderSide,
    Price, Quantity, Symbol, TimeInForce,
)
from nautilus_trader.trading import Strategy

SOL = InstrumentId.from_str("SOL-USD-PERP.HYPERLIQUID")
SIDE = {"bid": OrderSide.BUY, "ask": OrderSide.SELL}
RANK = {"lead": 0, "maker": 1, "cancel": 2, "taker": 3}  # Hyperliquid's order in a batch


def price(x):
    return Price.from_decimal_dp(Decimal(str(x)), 3)


def size(x):
    return Quantity.from_decimal_dp(Decimal(str(x)), 2)


def delta(action, row, sz, ts):
    order = BookOrder(SIDE[row["side"]], price(row["px"]), size(sz), row["oid"])
    return OrderBookDelta(SOL, action, order, 0, 0, ts, ts)


def change(row, ts):
    if row["kind"] == "add":
        return delta(BookAction.ADD, row, row["size_after"], ts)
    if row["kind"] == "remove":
        return delta(BookAction.DELETE, row, 0, ts)
    if row["size_after"]:  # a fill or a resize; a full fill is followed by its remove
        return delta(BookAction.UPDATE, row, row["size_after"], ts)
    return None


def feed(layout, blocks, seed, idle):
    """The rows NautilusTrader gets. `idle` is an order that never changes."""
    t0 = blocks[0][0]["ts_ns"] - 1_000_000_000
    rows = [OrderBookDeltas(SOL, [delta(BookAction.ADD, r, r["sz"], t0) for r in seed])]
    for block in blocks:
        ts, cut = block[0]["ts_ns"], len(block)
        if layout == "split":  # a block can hold several sorted runs: cut in the last
            start = max((i for i in range(1, len(block))
                         if RANK[block[i]["class"]] < RANK[block[i - 1]["class"]]), default=0)
            cut = next((i for i in range(start, len(block)) if block[i]["class"] == "taker"), cut)
        before = [d for r in block[:cut] if (d := change(r, ts))]
        after = [d for r in block[cut:] if (d := change(r, ts + 1))]
        if layout == "single":
            rows += before
            continue
        # Commands are released after a row, so there must be one before the takers.
        rows.append(OrderBookDeltas(SOL, before or [delta(BookAction.UPDATE, idle, idle["sz"], ts)]))
        if after:
            rows.append(OrderBookDeltas(SOL, after))
    return rows


class NextBlock(LatencyModel):
    """A command arrives at a block's time, never between two blocks.

    With a real delay: `times[bisect_left(times, now + delay)] - now`.
    """

    times = ()

    def get_insert_latency(self, command, ts_now):
        return self.times[bisect_right(self.times, ts_now)] - ts_now

    get_update_latency = get_delete_latency = get_insert_latency


class Probe(Strategy):
    def on_start(self):
        self.ids, self.filled = {}, set()
        for i, (ts, ask) in enumerate(self.plan):
            self.clock.set_time_alert_ns(f"send-{i}", ts + 2, lambda _, i=i, ask=ask: self.send(i, ask))

    def send(self, i, ask):
        order = self.order_factory.limit(
            SOL, OrderSide.BUY, size(1), price(ask), time_in_force=TimeInForce.IOC)
        self.ids[order.client_order_id] = i
        self.submit_order(order)

    def on_order_filled(self, event):
        self.filled.add(self.ids[event.client_order_id])


def nautilus(layout, blocks, seed, idle, plan):
    engine = BacktestEngine(BacktestEngineConfig(bypass_logging=True, run_analysis=False))
    latency = NextBlock()
    latency.times = [b[0]["ts_ns"] for b in blocks]
    engine.add_venue(
        venue=SOL.venue, oms_type=OmsType.NETTING, account_type=AccountType.MARGIN,
        starting_balances=[Money.from_str("10_000_000 USDC")], book_type=BookType.L3_MBO,
        fee_model=MakerTakerFeeModel(maker_rate=Decimal(0), taker_rate=Decimal(0)),
        latency_model=latency)
    usdc = Currency.from_str("USDC")
    engine.add_instrument(CryptoPerpetual(
        SOL, Symbol("SOL"), Currency.from_str("SOL"), usdc, usdc, False, 3, 2,
        Price.from_str("0.001"), Quantity.from_str("0.01"), 0, 0))
    probe = Probe()
    probe.plan = plan
    engine.add_strategy(probe)
    engine.add_data(feed(layout, blocks, seed, idle), validate=False)
    engine.run()
    filled = set(probe.filled)
    assert len(probe.ids) == len(plan)
    engine.dispose()
    return filled


class HyperghostProbe(hyperghost.Strategy):
    def __init__(self, times):
        self.times, self.plan = times, []

    def on_block(self, ctx):
        if ctx.ts_ns in self.times:
            ctx.submit("bid", ctx.best_ask, 1.0, "ioc")
            self.plan.append((ctx.ts_ns, ctx.best_ask))


def main():
    replay = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
    events = replay.events()
    blocks = [g.to_dicts() for _, g in events.group_by("height", maintain_order=True)]
    seed = replay.book_at(time_ns=events["ts_ns"][0] - 1).to_dicts()
    touched = set(events["oid"])
    idle = next(r for r in reversed(seed) if r["oid"] not in touched)

    probe = HyperghostProbe({b[0]["ts_ns"] for b in blocks[10:-10:20]})
    fills = replay.simulate(probe, latency=1).fills
    ours = set(fills["order_id"].to_list())
    print(f"{len(probe.plan)} IOC orders; hyperghost fills {len(ours)}")
    for layout in ("single", "batched", "split"):
        theirs = nautilus(layout, blocks, seed, idle, probe.plan)
        print(f"NautilusTrader, {layout:8} fills {len(theirs)}: "
              f"{len(theirs - ours)} that hyperghost does not, {len(ours - theirs)} missing")


if __name__ == "__main__":
    main()
