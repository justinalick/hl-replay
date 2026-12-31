from types import SimpleNamespace

import pytest

from hyperghost.rolling_fees import RollingFees


@pytest.mark.parametrize("after", [(0, 400), (400, 0)])
def test_priority_growth_cannot_mask_other_counter_reset(after):
    fees = RollingFees([(0, 0, 0)])
    block = SimpleNamespace(
        ts_ns=1, updated=["A"], new_fills=[], decimals=lambda m: (0, 0),
        priority=lambda m: (100, 200),
    )
    fees.on_block(block)
    block.ts_ns = 2
    block.priority = lambda m: after
    with pytest.raises(ValueError, match="priority counter reset"):
        fees.on_block(block)
    assert fees.priority == 3
    assert fees.raw["A"] == 300
    block.priority = lambda m: (200, 300)
    fees.on_block(block)
    assert fees.priority == 5


def test_rejected_multi_market_block_does_not_charge_or_roll_day():
    from hyperghost.rolling_fees import DAY

    fees = RollingFees([(0, 0, 0), (10, 1, 2)], history={-1: 10}, days=1)
    block = SimpleNamespace(
        ts_ns=1, updated=["A", "B"], new_fills=[], decimals=lambda m: (0, 0),
        priority=lambda m: (100, 0),
    )
    fees.on_block(block)
    rows = list(fees.rows)
    block.ts_ns = DAY
    block.priority = lambda m: (300 if m == "A" else 0, 0)
    with pytest.raises(ValueError, match="priority counter reset"):
        fees.on_block(block)
    assert fees.priority == 2
    assert fees.raw == {"A": 100, "B": 100}
    assert fees.rows == rows
    assert fees.day == 0 and fees.tier == (10, 1, 2)
    assert fees.volume == {-1: 10}
    # A corrected block can have a smaller A total than the rejected sample.
    block.priority = lambda m: (200, 0)
    fees.on_block(block)
    assert fees.priority == 4
    assert fees.day == 1 and fees.tier == (0, 0, 0)
