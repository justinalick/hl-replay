"""Each resolution of the PnL path needs just one serial correlation check."""

import pytest

from hyperghost import backtest


@pytest.mark.parametrize("trend, expected, verdict", [
    (False, [40], "profit"),
    (True, [40, 20, 10], "too_short"),
])
def test_correlation_is_computed_once_per_scale(monkeypatch, trend, expected, verdict):
    lengths = []
    original = backtest._lag1

    def observe(buckets):
        lengths.append(len(buckets))
        return original(buckets)

    monkeypatch.setattr(backtest, "_lag1", observe)
    points = {i: i + 1 if trend else 1 + i % 2 for i in range(40)}
    got = backtest._judge(points, 60)
    assert got["verdict"] == verdict
    assert got["buckets"] == expected[-1]
    assert got["net"] == sum(points.values())
    assert lengths == expected
