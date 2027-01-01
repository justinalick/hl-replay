"""Strategy-owned lists must never connect independent backtests."""

import hashlib
import json

from hyperghost import backtest, kit


class TakeSize(kit.JoinTouch):
    def __init__(self, options):
        super().__init__(options["sizes"].pop(0))


def test_step_does_not_consume_the_next_steps_size(monkeypatch):
    monkeypatch.setitem(kit.BASELINES, "take_size", TakeSize)
    options = {"sizes": [0.3, 0.6]}
    steps = [{"fixture": "SOL"}, {"fixture": "xyz:GOLD"}]
    cfg = {"strategy": "take_size", "grid": {"options": [options]}, "steps": steps}
    got = backtest.walk_forward(cfg, workers=1)
    direct = backtest.walk_forward({"strategy": "join_touch", "grid": {"size": [0.3]}, "steps": steps}, workers=1)
    assert got["test"] == direct["test"]
    assert got["config"] == cfg
    assert got["config_sha256"] == hashlib.sha256(json.dumps(cfg, sort_keys=True).encode()).hexdigest()
    assert got["folds"][0]["chosen"] == {"options": options}
    assert [r["params"] for r in got["runs"]] == [{"options": options}] * 2


def test_delays_start_with_the_same_strategy_settings(monkeypatch):
    monkeypatch.setitem(kit.BASELINES, "take_size", TakeSize)
    params = {"options": {"sizes": [0.3, 0.6]}}
    cfg = {"strategy": "take_size", "params": params, "windows": [{"fixture": "SOL"}], "latencies": [1, 2]}
    got = backtest.break_even(cfg, workers=1)
    direct = backtest.break_even({**cfg, "strategy": "join_touch", "params": {"size": 0.3}}, workers=1)
    assert [r["net"] for r in got["rows"]] == [r["net"] for r in direct["rows"]]
    assert got["config"] == cfg
    assert [r["windows"][0]["params"] for r in got["rows"]] == [params] * 2
