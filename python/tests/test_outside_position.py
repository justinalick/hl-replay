"""A genuinely open hedge needs a mark even when the quantity is small."""

import polars as pl
import pytest

import hyperghost
from hyperghost import outside


@pytest.mark.parametrize("orders,position", [
    ([0.1, 0.2, -0.3], 0.0),
    ([-1e-13], -1e-13),
    ([1.0, 1e-17, -1.0], 1e-17),
])
def test_hedge_position_matches_callbacks_and_requires_mark(orders, position):
    replay = hyperghost.OxfordReplay(*hyperghost.fixture_paths())
    start = replay.top_of_book()["ts_ns"][0]
    feed = outside.Feed(pl.DataFrame({"exch_ns": [start], "bid": [1e14], "ask": [1e14]}), delay_ms=0)
    observed = []

    class Orders:
        def on_block(self, ctx):
            if ctx.block == 0:
                for size in orders:
                    ctx.hedge("v", "buy" if size > 0 else "sell", abs(size))
            elif ctx.hedge_fills:
                observed.append(ctx.hedge_position["v"])

    sim = outside.simulate(replay, Orders(), {"v": feed}, block_seen=0,
                           hedges={"v": outside.Hedge(0, 0, max_quote_age_ms=0)})
    leg = sim.hedge_pnl["v"]
    assert observed == [position]
    assert leg["position"] == sim.total["position"] == position
    assert leg["mark"] is None
    if position:
        assert leg["inventory"] is leg["net"] is sim.total["net"] is None
    else:
        assert leg["inventory"] == leg["net"] == sim.total["net"] == 0
