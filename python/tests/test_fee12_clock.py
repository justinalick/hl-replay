"""The fee clock orders events within a UTC day too."""

from types import SimpleNamespace

import pytest

from hyperghost.rolling_fees import DAY, RollingFees


def test_reversed_intra_day_cut_is_atomic():
    fees = RollingFees([(0, 100, 200), (10, 1, 2)], history={0: 10}, days=1)
    key = SimpleNamespace(market="X")
    fill = SimpleNamespace(key=key, price=3, lots=2, liquidity="maker")
    block = SimpleNamespace(
        ts_ns=DAY + 20, updated=["X"], new_fills=[fill],
        priority=lambda _: (100, 0), decimals=lambda _: (0, 0)
    )
    fees.on_block(block)
    before = fees.rows[:], dict(fees.volume), fees.trading, fees.priority, dict(fees.raw)
    block.ts_ns -= 1
    block.priority = lambda _: (300, 0)
    with pytest.raises(ValueError, match="clock reversed"):
        fees.on_block(block)
    assert (fees.rows, fees.volume, fees.trading, fees.priority, fees.raw) == before
    assert fees.advance(DAY + 20) == (10, 1, 2)
    block.ts_ns = DAY + 21
    block.priority = lambda _: (200, 0)
    fees.on_block(block)
    assert fees.priority == 2 and fees.trading == 12
