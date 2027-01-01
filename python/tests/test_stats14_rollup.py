"""Clock grouping must not change the observed bootstrap threshold."""

import json
import math
import random

import pytest

from hyperghost import backtest, kit


@pytest.mark.parametrize("tick", [1.0, 2.0**-40])
def test_daily_bootstrap_uses_the_selected_training_total(monkeypatch, tick):
    # The first day has a unit gain below the spacing at its large return.
    # Another day offsets that large return, leaving the gain material.
    large = 10**16
    pairs = [(large, 1), (-large, 0), (2, -2), (3, -3), (4, -4), (5, -5)]
    pnl = {d * 24 + h: x * tick for d, pair in enumerate(pairs) for h, x in enumerate(pair)}
    monkeypatch.setattr(kit, "_bounds", lambda w: ("SOL", 100 * w["i"], 100 * (w["i"] + 1)))
    monkeypatch.setattr(kit, "_resolved", lambda w, role: {"role": role})

    def run(jobs, *args):
        return [{"market": "SOL", "params": j["params"], "fills": 1, "unpaid_funding_hours": 0,
                 "_buckets": pnl if j["params"]["v"] else dict.fromkeys(pnl, 0.0)} for j in jobs]

    monkeypatch.setattr(kit, "_map", run)
    cfg = {"strategy": "x", "grid": {"v": [0, 1]}, "bucket_s": 3600, "steps": [{"i": 0}, {"i": 1}]}
    result = backtest.walk_forward(cfg, workers=1)
    fold, = result["folds"]
    assert fold["chosen"] == {"v": 1}
    assert fold["train"]["net"] == tick
    daily = [sum(pair) for pair in pairs]
    rng = random.Random(0)
    reached = sum((sum(rng.choices(daily, k=6)) - 1) * math.sqrt(6 / 5) >= 1 for _ in range(2000))
    assert fold["luck_p"] == (1 + reached) / 2001
    json.dumps(result, allow_nan=False)


def test_widened_bootstrap_carries_small_returns_between_groups():
    pnl = {0: 1e16, 1: 1.0, 2: -1e16, 3: 0.0}
    merged = backtest._bootstrap_buckets(pnl, 60, 2, False)
    assert merged == {0: 10**16 + 1, 1: -(10**16)}
    assert backtest._bootstrap_buckets(pnl, 60, 1, False) is pnl


def test_daily_interval_uses_the_return_left_after_cancellation():
    pnl = {
        d * 24 + h: x
        for d in range(5)
        for h, x in enumerate([1e16, 1.0 if d == 0 else 0.0, -1e16])
    }
    report = backtest._judge(pnl, 3600)
    assert report["net"] == 1.0
    assert [r["net"] for r in report["by_day"]] == [1.0, 0.0, 0.0, 0.0, 0.0]
    assert report["day_low"] < 0 < report["day_high"]


def test_interval_rebuilds_each_width_from_the_original_buckets(monkeypatch):
    # Force two rounds of widening. Summing the rounded two-minute
    # observations would lose the gain in every four-minute group.
    pnl = dict(enumerate([1e16, 1.0, -1e16, 0.0] * 10))
    monkeypatch.setattr(backtest, "_lag1", lambda b: float(len(b) > 10))
    report = backtest._judge(pnl, 60)
    assert report["bucket_s"] == 240
    assert report["active_buckets"] == 10
    assert report["low"] == report["high"] == report["net"] == 10.0
