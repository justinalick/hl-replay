"""Sparse bootstraps still draw each quiet bucket with full weight."""

import math
import random
import statistics

import pytest

from hyperghost import backtest


@pytest.mark.parametrize("dense", [False, True])
def test_sparse_draws_match_explicit_sampling_with_quiet_buckets(dense):
    n, draws = 100, 200
    rows = [{0: -1, 75: 2}, {10: 2, 11: -3, 12: 1}, {k: 0 for k in range(n)}, {1: -7}]
    if dense:
        rows.append({i: i % 3 - 1 for i in range(n)})
    rng = random.Random(14)
    tops = []
    for _ in range(draws):
        sample = rng.choices(range(n), k=n)
        tops.append(max(sum(r.get(i, 0) for i in sample) - sum(r.values()) for r in rows))
    luck, p = backtest._best_of_many(rows, seed=14, draws=draws)
    assert luck == pytest.approx(statistics.mean(tops) * math.sqrt(n / (n - 1)))
    assert p == (1 + sum(x * math.sqrt(n / (n - 1)) >= 1 for x in tops)) / (1 + draws)
