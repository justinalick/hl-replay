from types import SimpleNamespace as NS
from fractions import Fraction
import pytest
from hyperghost.rolling_fees import RollingFees, DAY


def test_completed_days_priority_and_rebates():
    fees = RollingFees([(0, 100, 200), (1000000, -5, 100)], days=2)
    f = NS(key=NS(market="A"), price=1000000, lots=1, liquidity="maker")
    p = NS(
        ts_ns=1,
        updated=["A"],
        new_fills=[f],
        priority=lambda m: (50000000, 0),
        decimals=lambda m: (4, 2),
    )
    fees.on_block(p)
    p.ts_ns = DAY - 1
    fees.on_block(p)
    assert fees.trading == 200 and fees.priority == Fraction(1, 2)
    p.ts_ns = DAY
    fees.on_block(p)
    assert fees.trading == 195 and fees.advance(4 * DAY)[1] == 100
    with pytest.raises(ValueError):
        fees.advance(0)


def test_reject_forward_volume():
    with pytest.raises(ValueError):
        RollingFees([(0, 1, 2)], history={2: 10}).advance(DAY)


@pytest.mark.parametrize("tiers", [[()], [(), (10, 1, 2)], [(0, 1, 2), ()]])
def test_empty_tier_is_an_invalid_schedule(tiers):
    with pytest.raises(ValueError, match="invalid fee schedule"):
        RollingFees(tiers)
