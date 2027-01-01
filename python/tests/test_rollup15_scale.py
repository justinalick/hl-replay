"""Compare the grouped bootstrap with exact rational addition."""
from fractions import Fraction
import random

import pytest

from hyperghost import backtest


@pytest.mark.parametrize("days,width", [(False, 2), (False, 12), (True, 24)])
def test_denominators_can_change_in_either_direction(days, width):
    rng = random.Random(412)
    values = [1e16, 1., -1e16, 2.0**-1074, 0., 1.25, -2.0**-91, -0.25]
    rows = [(i, rng.choice(values)) for i in range(168)]
    rng.shuffle(rows)
    expected = {}
    for k, x in rows:
        expected[k // width] = expected.get(k // width, 0) + Fraction(x)
    assert backtest._bootstrap_buckets(dict(rows), 3600, width, days) == expected
