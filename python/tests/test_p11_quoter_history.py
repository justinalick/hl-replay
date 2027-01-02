import pytest

import hyperghost as hg
from hyperghost import kit


@pytest.mark.parametrize("base", [kit.JoinTouch, kit.InventorySkew])
@pytest.mark.parametrize("latency", [1, 4])
def test_quote_side_history_tracks_pending_orders_and_fills(base, latency):
    class Checked(base):
        def quotes(self, ctx):
            assert ctx.open.keys() <= self.side_of.keys()
            assert all(oid in self.side_of for oid, *_ in ctx.fills)
            return super().quotes(ctx)

    strategy = Checked(0.3)
    sim = hg.NodeReplay(**hg.node_fixture_paths()).simulate(strategy, latency=latency)
    assert sim.orders.height > 1000
    assert strategy.position == sim.pnl["position"]
    assert len(strategy.side_of) < 100
