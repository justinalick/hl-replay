"""Strategies may consume their nested JSON settings as mutable state."""

import hashlib
import json

import hyperghost
from hyperghost import kit


class Consume(hyperghost.Strategy):
    def __init__(self, plan, name):
        self.size = plan["sizes"].pop()


def test_sweep_keeps_original_plan_and_hash(tmp_path):
    cfg = {"strategy": f"{__name__}:Consume", "grid": {"plan": [{"sizes": [1]}], "name": ["a", "b"]},
           "train": [{"fixture": "SOL"}], "test": [{"fixture": "xyz:GOLD"}]}
    out = tmp_path / "report.json"
    result = kit.sweep(cfg, workers=1, out=out)
    assert result["config"] == cfg
    assert result["config_sha256"] == hashlib.sha256(json.dumps(cfg, sort_keys=True).encode()).hexdigest()
    assert result["chosen"] == {"plan": {"sizes": [1]}, "name": "a"}
    assert result["train"][0]["params"] == result["test"][0]["params"] == result["chosen"]
    assert kit.sweep(json.loads(out.read_text())["config"], workers=1) == result


def test_batched_variants_can_consume_the_same_plan(monkeypatch):
    plan = {"sizes": [1]}
    jobs = [{"strategy": f"{__name__}:Consume", "params": {"plan": plan, "name": name}, "simulate": {}}
            for name in ("a", "b")]
    monkeypatch.setattr(hyperghost, "_segments", lambda windows, runs, **options: [s.size for s, _ in runs])
    assert kit._simulate_together([], jobs) == [1, 1]
    assert plan == {"sizes": [1]}
