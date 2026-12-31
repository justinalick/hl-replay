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
