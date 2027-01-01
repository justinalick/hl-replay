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


@pytest.mark.parametrize("invalid", [float(21000 * DAY - 1), float("nan")])
def test_fee_clock_rejects_inexact_instants_before_pruning_history(invalid):
    fees = RollingFees([(0, 100, 200), (100, -5, 100)], days=1, history={20998: 100})
    with pytest.raises(ValueError, match="clock"):
        fees.advance(invalid)
    assert fees.day is None
    assert fees.volume == {20998: 100}
    assert fees.advance(21000 * DAY - 1)[1] == -5
    assert fees.advance(21000 * DAY)[1] == 100


@pytest.mark.parametrize("invalid", [True, -1])
def test_fee_clock_requires_nonnegative_nanoseconds(invalid):
    fees = RollingFees([(0, 100, 200)])
    with pytest.raises(ValueError, match="clock"):
        fees.advance(invalid)
    assert fees.day is None


def test_warm_start_preserves_fractional_spot_volume_across_midnight():
    tiers = [(0, 100, 200), (20_100_201, -5, 100)]
    fees = RollingFees(tiers)
    fill = NS(key=NS(market="@1"), price=10001, lots=100001, liquidity="maker")
    block = NS(
        ts_ns=DAY - 1,
        updated=["@1"],
        new_fills=[fill],
        priority=lambda m: (0, 0),
        decimals=lambda m: (4, 4),
    )
    fees.on_block(block)
    assert fees.volume[0] == Fraction(1_000_110_001, 100)
    resumed = RollingFees(tiers, history=fees.volume)
    # The two days add up to the inclusive tier floor exactly. Rounding
    # down the first day's volume would miss the rebate by one quote atom.
    block.ts_ns = DAY
    fill.price = 10099
    for ledger in (fees, resumed):
        ledger.on_block(block)
        assert ledger.advance(2 * DAY) == tiers[1]


@pytest.mark.parametrize("bad", [Fraction(-1, 100), 1.0, True])
def test_fee_history_requires_exact_nonnegative_volume(bad):
    with pytest.raises(ValueError, match="invalid fee schedule"):
        RollingFees([(0, 100, 200)], history={0: bad})
