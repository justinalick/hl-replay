"""Zero trading rates leave priority payments on their own blocks."""

from types import SimpleNamespace

import pytest

from hyperghost import backtest


@pytest.mark.parametrize("rate,charged", [(0.0, {}), (-0.01, {0: -1.0})])
def test_skip_zero_trading_rates_without_dropping_placement_cost(rate, charged):
    sim = SimpleNamespace(
        assumptions={"options": {"maker_fee": rate, "taker_fee": 0.0}},
        pnl={"alo_priority_fees": 0.125, "taker_priority_fees": 0.0},
        orders={"live_block": [1], "px": [50.0], "sz": [2.0], "tif": ["alo"],
                "status": ["resting"], "replaces": [None]},
        fills={"block": [0], "px": [100.0], "sz": [1.0], "liquidity": ["maker"]},
    )
    assert backtest._fees_by_block(sim) == {**charged, 1: 0.125}
