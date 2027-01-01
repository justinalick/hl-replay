"""A secondary estimate can exist even when its uncertainty is unavailable."""
import sys
from pathlib import Path

import pytest

pytest.importorskip("numpy")
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import latency
import m9_pooled
import priority_rules
import queue_value
import toxicity


@pytest.mark.parametrize("study", [m9_pooled, priority_rules, queue_value, latency, toxicity])
def test_missing_interval(study):
    unavailable = {"value": None, "lo": None, "hi": None, "p": None}
    assert study.fmt(unavailable) == "n/a"
    point = dict(unavailable, value=0.25)
    assert "0.25" in study.fmt(point)
    assert "[" not in study.fmt(point)
    if study is not queue_value:
        assert "25." in study.fmt(point, True)
    assert "[" in study.fmt(dict(point, lo=0, hi=0.5))
