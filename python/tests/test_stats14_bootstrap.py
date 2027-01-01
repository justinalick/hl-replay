"""Compare White's reality check with integer PnL draws, including ties."""

import math
import random
import statistics

import pytest

from hyperghost import backtest


@pytest.mark.parametrize("units", [
    [1] * 29 + [-29],
    [1, 2, 3, -6] * 3,
    [1] * 29 + [-28],
    [1] * 29 + [-30],
])
@pytest.mark.parametrize("tick", [1.0, 2.0**-45])
def test_zero_draws_reach_a_flat_training_result(units, tick):
    rng = random.Random(0)
    n, draws = len(units), 2000
    observed = sum(units)
    reached = 0
    for _ in range(draws):
        gain = sum(rng.choices(units, k=n)) - observed
        reached += gain * math.sqrt(n / (n - 1)) >= observed
    row = dict(enumerate(x * tick for x in units))
    luck, p = backtest._best_of_many([row])
    assert luck == 0
    assert p == (1 + reached) / (1 + draws)


def test_best_of_several_is_centered_on_each_variants_own_total():
    rows = [[1, 2, -8, 3, 2], [1, -4, 5, -2, -2]]
    rng = random.Random(14)
    tops = []
    for _ in range(600):
        sample = rng.choices(range(5), k=5)
        tops.append(max(sum(r[i] for i in sample) - sum(r) for r in rows))
    luck, p = backtest._best_of_many([dict(enumerate(r)) for r in rows], seed=14, draws=600)
    assert p == (1 + sum(x >= 0 for x in tops)) / 601
    assert luck == pytest.approx(statistics.mean(tops) * math.sqrt(5 / 4))
