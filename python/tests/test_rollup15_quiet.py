"""Controls for single active buckets and constant comparison strategies."""
import math
import random
import statistics

import pytest

from hyperghost import backtest


@pytest.mark.parametrize("kind", ["only", "mixed", "quiet"])
def test_one_changed_bucket_uses_its_own_count(kind):
    n = 48
    returns = [dict.fromkeys(range(n), 0), dict.fromkeys(range(n), -2)]
    returns[1][17] = 5
    if kind == "mixed":
        returns.append({i: i % 5 - 2 for i in range(n)})
    if kind == "only":
        returns.pop(0)
    rng = random.Random(5)
    tops = []
    for _ in range(100):
        sample = rng.choices(range(n), k=n)
        tops.append(max(sum(r[k] for k in sample) - sum(r.values()) for r in returns) * math.sqrt(n / (n - 1)))
    observed = max(sum(r.values()) for r in returns)
    expected = (1 + sum(x >= observed for x in tops)) / 101
    luck = 0.0 if kind == "only" else max(0.0, statistics.mean(tops))
    assert backtest._best_of_many(returns, seed=5, draws=100) == (luck, expected)


def test_all_constant_totals_reduce_to_a_zero_draw():
    flat = dict.fromkeys(range(5), 0.0)
    positive = dict.fromkeys(range(5), 2.0)
    assert backtest._best_of_many([flat], draws=100) == (0., 1.)
    assert backtest._best_of_many([flat, positive], draws=100) == (0., 1 / 101)
