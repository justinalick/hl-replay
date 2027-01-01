"""Net fees after valuing inventory, as in native PnL."""

from types import SimpleNamespace

import pytest

from hyperghost import backtest


@pytest.mark.parametrize("fee", [1e-7, 2e-5])
def test_small_priority_fee_survives_a_large_offsetting_position(fee):
    # One filled bid and an unfilled post-only order. Its fee falls on
    # block 1 even though gross marked PnL stays zero in both blocks.
    sim = SimpleNamespace(
        fills={"side": ["bid"], "block": [0], "px": [100000.0], "sz": [100000.0],
               "liquidity": ["taker"]},
        orders={"live_block": [1], "px": [100000.0], "sz": [0.0001],
                "tif": ["alo"], "status": ["resting"], "replaces": [None]},
        pnl={"net": -fee, "alo_priority_fees": fee, "taker_priority_fees": 0.0},
        assumptions={"options": {"maker_fee": 0.0, "taker_fee": 0.0}},
    )
    got = backtest._buckets([1, 11], [100000.0] * 2, sim, [], 10)
    assert got == pytest.approx({0: 0.0, 1: -fee}, abs=1e-14)
