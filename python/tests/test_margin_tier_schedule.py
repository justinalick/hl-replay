from fractions import Fraction

import pytest

from hyperghost.portfolio_margin import Margin, requirements


@pytest.mark.parametrize(
    "tiers",
    [
        [],
        [(1, 10)],
        [(0, -10)],
        [(0, 0)],
        [(0, True)],
        [(False, 5)],
        [(0, 20), (100, 10), (50, 5)],
        [(0, 20), (50, 10), (50, 5)],
        [(0, 10), (50, 20)],
    ],
)
def test_direct_requirements_rejects_the_same_invalid_tiers_as_margin(tiers):
    with pytest.raises(ValueError, match="invalid leverage tiers"):
        Margin({"cross": 0}, {"X": "cross"}, {"X": tiers}, {})
    with pytest.raises(ValueError, match="invalid leverage tiers"):
        requirements(100, tiers)


@pytest.mark.parametrize("value", [0, 99, 100, 101, 200])
def test_one_shot_tiers_use_inclusive_leverage_floors(value):
    schedule = ((0, 20), (100, 10), (200, 10))
    initial = Fraction(value, 20 if value < 100 else 10)
    maintenance = Fraction(min(value, 100), 40) + Fraction(max(value - 100, 0), 20)
    assert requirements(value, iter(schedule)) == (initial, maintenance)
    assert requirements(value, schedule) == (initial, maintenance)


@pytest.mark.parametrize("value", [-1, True, 1.5])
def test_invalid_notionals_remain_invalid(value):
    with pytest.raises(ValueError, match="invalid notional"):
        requirements(value, [(0, 10)])
