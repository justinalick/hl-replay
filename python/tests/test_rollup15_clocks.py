"""Compare closest counted day with a direct scan, including ties and gaps."""
import math
import random

from hyperghost import backtest


def test_short_days_follow_the_closest_full_session():
    # Neither insertion order nor the direction of the missing day matters.
    counted = [2, 6, 15, 40]
    short = [0, 3, 4, 5, 12, 31, 41]
    rows = [(d * 24 + h, float(d)) for d in counted for h in range(6)]
    rows.extend((d * 24, float(d)) for d in short)
    expected = {d: math.fsum(x for k, x in rows
                            if min(counted, key=lambda c: (abs(k // 24 - c), c)) == d)
                for d in counted}
    random.Random(3).shuffle(rows)
    assert backtest._days(dict(rows), 3600) == (expected, len(short))
    assert backtest._days({}, 3600) == ({}, 0)
