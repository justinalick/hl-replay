from decimal import Decimal

import pytest

import hyperghost as hg
from hyperghost import kit


@pytest.mark.parametrize("side,limit", [("buy", 100), ("sell", 1)])
@pytest.mark.parametrize("size", [10_000, 100_000_000])
def test_partial_fills_leave_exact_ioc_and_final_remainder(side, limit, size):
    replay = hg.NodeReplay(**hg.node_fixture_paths())
    strategy = kit.PassiveThenCross(side, size, limit, patience=500)
    sim = replay.simulate(strategy)
    assert sim.orders["tif"].to_list() == ["alo", "ioc"]
    left = Decimal(size)
    for qty, liquidity in zip(sim.fills["sz"], sim.fills["liquidity"]):
        if liquidity == "maker":
            left -= Decimal(str(qty))
    assert 0 < left < size
    assert Decimal(str(sim.orders["sz"][1])) == left
    assert strategy.left == float(Decimal(size) - sum(Decimal(str(q)) for q in sim.fills["sz"]))


@pytest.mark.parametrize("size", [0.1 + 0.2, 0.299999999999])
def test_fully_filled_near_grid_size_has_no_fallback_dust(size):
    replay = hg.NodeReplay(**hg.node_fixture_paths())
    strategy = kit.PassiveThenCross("buy", size, 100, patience=500)
    sim = replay.simulate(strategy)
    assert sim.pnl["position"] == 0.3
    assert sim.orders["tif"].to_list() == ["alo"]
    assert strategy.left == 0
