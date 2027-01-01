"""A sequence of decimal orders shares exactly the size at the touch."""

import polars as pl
import pytest

import hyperghost
from hyperghost import outside


@pytest.mark.parametrize("side", ["buy", "sell"])
@pytest.mark.parametrize("shown,orders", [(0.3, [0.1, 0.2]), (1.0, [0.1] * 10)])
def test_decimal_orders_exhaust_quote_once(side, shown, orders):
    replay = hyperghost.OxfordReplay(*hyperghost.fixture_paths())
    start = replay.top_of_book()["ts_ns"][0]
    feed = outside.Feed(pl.DataFrame({"exch_ns": [start], "bid": [100.0], "ask": [101.0],
                                     "bid_sz": [shown], "ask_sz": [shown]}), delay_ms=0)

    class Orders:
        def on_block(self, ctx):
            if ctx.block == 0:
                for size in [*orders, 0.1]:
                    ctx.hedge("v", side, size)

    sim = outside.simulate(replay, Orders(), {"v": feed}, block_seen=0,
                           hedges={"v": outside.Hedge(0, 0.01)})
    assert sim.hedges["status"].to_list() == ["filled"] * len(orders) + ["missed"]
    assert sim.hedges["filled"].to_list() == [*orders, 0.0]
    assert sim.hedges["fee"][-1] == 0
    assert sim.hedge_pnl["v"]["unfilled"] == 1


def test_partial_fill_rounding_to_requested_size_still_closes_the_position():
    replay = hyperghost.OxfordReplay(*hyperghost.fixture_paths())
    start = replay.top_of_book()["ts_ns"][0]
    feed = outside.Feed(pl.DataFrame({"exch_ns": [start], "bid": [1.0], "ask": [1.0],
                                     "bid_sz": [1.0], "ask_sz": [1.0]}), delay_ms=0)
    observed = []

    class Orders:
        def on_block(self, ctx):
            if ctx.block == 0:
                ctx.hedge("v", "buy", 1e-17)
                ctx.hedge("v", "buy", 1.0)
                ctx.hedge("v", "sell", 1.0)
            elif ctx.hedge_fills:
                assert all(type(h["filled"]) is float for h in ctx.hedge_fills)
                observed.append(ctx.hedge_position["v"])

    sim = outside.simulate(replay, Orders(), {"v": feed}, block_seen=0,
                           hedges={"v": outside.Hedge(0, 0)})
    assert sim.hedges["status"].to_list() == ["filled", "partial", "filled"]
    assert sim.hedge_pnl["v"]["unfilled"] == 1
    assert observed == [0.0]
    assert sim.hedge_pnl["v"]["position"] == 0.0
