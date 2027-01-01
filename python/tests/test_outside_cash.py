"""A hedge round trip at one price cannot earn or lose cash."""

import polars as pl
import pytest

import hyperghost
from hyperghost import outside


@pytest.mark.parametrize("side", ["buy", "sell"])
def test_decimal_round_trip_at_one_price(side):
    replay = hyperghost.OxfordReplay(*hyperghost.fixture_paths())
    start = replay.top_of_book()["ts_ns"][0]
    px = 10_000_000_000_000_002.0
    feed = outside.Feed(pl.DataFrame({"exch_ns": [start], "bid": [px], "ask": [px]}), delay_ms=0)

    class Orders:
        def on_block(self, ctx):
            if ctx.block == 0:
                ctx.hedge("v", side, 0.1)
                ctx.hedge("v", side, 0.2)
                ctx.hedge("v", "sell" if side == "buy" else "buy", 0.3)

    sim = outside.simulate(replay, Orders(), {"v": feed}, block_seen=0,
                           hedges={"v": outside.Hedge(0, 0)})
    leg = sim.hedge_pnl["v"]
    assert sim.hedges["status"].to_list() == ["filled"] * 3
    assert sim.hedges["filled"].to_list() == [0.1, 0.2, 0.3]
    assert sim.hedges["px"].to_list() == [px] * 3
    assert leg["position"] == 0
    assert leg["cash"] == leg["gross"] == leg["net"] == sim.total["net"] == 0


@pytest.mark.parametrize("delay", [0, 86_400_000])
def test_mark_at_execution_price_has_zero_gross_even_before_reply(delay):
    replay = hyperghost.OxfordReplay(*hyperghost.fixture_paths())
    start = replay.top_of_book()["ts_ns"][0]
    px = 10_000_000_000_000_002.0
    feed = outside.Feed(pl.DataFrame({"exch_ns": [start], "bid": [px], "ask": [px]}), delay_ms=0)

    class Buy:
        def on_block(self, ctx):
            if ctx.block == 0:
                ctx.hedge("v", "buy", 0.14)
            elif delay:
                assert not ctx.hedge_fills and ctx.hedge_position["v"] == 0

    sim = outside.simulate(replay, Buy(), {"v": feed}, block_seen=0,
                           hedges={"v": outside.Hedge(delay, 0, max_quote_age_ms=200_000_000)})
    leg = sim.hedge_pnl["v"]
    assert leg["position"] == 0.14
    assert leg["mark"] == px
    assert leg["cash"] == -leg["inventory"]
    assert leg["gross"] == leg["net"] == sim.total["net"] == 0
