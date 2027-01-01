"""The first post-fill quote cannot serve as a pre-fill midpoint."""

from types import SimpleNamespace

import polars as pl
import pytest

import hyperghost
from hyperghost import kit


class Cross(hyperghost.Strategy):
    def on_start(self, ctx):
        self.start = (ctx.best_bid + ctx.best_ask) / 2
        ctx.submit("bid", ctx.best_ask, 0.1, "ioc")


def test_first_block_spread_uses_the_book_at_submission():
    gold = hyperghost.NodeReplay(**hyperghost.node_fixture_paths("xyz:GOLD"))
    strategy = Cross()
    sim = gold.simulate(strategy)
    assert sim.fills["block"].to_list() == [0]
    mids = kit._mids(gold)
    assert strategy.start == pytest.approx(3674.15)
    assert mids[0] == pytest.approx(3674.25)
    parts = kit.decompose(gold, sim)
    assert parts["spread"] == pytest.approx(-0.015)
    assert parts["markout"] == pytest.approx((mids[10] - strategy.start) * 0.1)
    assert abs(parts["check"]) < 1e-9
    segmented = hyperghost.simulate_segments([gold], Cross())
    assert kit.decompose(None, segmented, mids=mids, seed_mid=strategy.start) == parts
    with pytest.raises(ValueError, match="no mid"):
        kit.decompose(None, segmented, mids=mids)
    job = {"strategy": f"{__name__}:Cross", "params": {}, "simulate": {}, "horizon_blocks": 10}
    assert kit._stretch([gold], [job])[0]["spread"] == pytest.approx(-0.015)


def test_one_sided_start_does_not_borrow_the_fill_blocks_mid():
    sim = SimpleNamespace(fills=pl.DataFrame({"block": [1], "side": ["bid"], "px": [99], "sz": [1]}),
                          pnl={"fees": 0, "net": 2, "position": 1, "mark": 101})
    with pytest.raises(ValueError, match="no mid"):
        kit.decompose(None, sim, mids=[None, 100, 101])
