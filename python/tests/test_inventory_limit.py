"""Rounding a sequence of fills must not reopen a capped side."""

import hyperghost as hg
from hyperghost import kit


def test_sol_quotes_stop_at_exact_lot_limit():
    class Check(kit.InventorySkew):
        lots = 0
        reached = False

        def quotes(self, ctx):
            for oid, _, size, _ in ctx.fills:
                lots = round(100 * size)
                self.lots += lots if self.side_of[oid] == "bid" else -lots
            bid, ask = super().quotes(ctx)
            if self.lots <= -30:
                self.reached = True
                assert ask is None, (ctx.block, self.lots, self.position)
            if self.lots >= 30:
                self.reached = True
                assert bid is None, (ctx.block, self.lots, self.position)
            return bid, ask

    strategy = Check(size=0.3, max_position=0.3)
    sim = hg.NodeReplay(**hg.node_fixture_paths()).simulate(strategy)
    assert strategy.reached
    assert strategy.position == sim.pnl["position"] == strategy.lots / 100
