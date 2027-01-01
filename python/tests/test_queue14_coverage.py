"""A failed resample is neither a coverage hit nor an observed miss."""
import json
from pathlib import Path
import sys
from types import SimpleNamespace

import pytest

np = pytest.importorskip("numpy")
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import queue_value as qv


@pytest.fixture
def design(tmp_path, monkeypatch):
    pop = np.array([[1., 1., 1., 1., 1., 0., 1., 0.]])
    monkeypatch.setattr(qv, "minute_vectors", lambda *args: pop)
    return SimpleNamespace(seed=2, reps=3, boot=199, twins=[], out=tmp_path / "report.json")


def test_constant_days_stop_cleanly(design):
    with np.errstate(all="ignore"), pytest.raises(SystemExit, match="no valid replications"):
        qv.cmd_coverage(design)
    assert not design.out.exists()


def test_undefined_sample_does_not_dilute_coverage(design, monkeypatch):
    now = iter([None, 0, 1] * 9)

    def sample(*args):
        lo = next(now)
        return {"lo": lo, "hi": 2 if lo is not None else None}

    monkeypatch.setattr(qv.m9, "wild_t", sample)
    qv.cmd_coverage(design)
    for h in json.loads(design.out.read_text())["horizons"].values():
        for run in h["designs"].values():
            assert run["coverage"] == 1
            assert run["failed_reps"] == 1
            assert run["median_width_bps"] == 1.5
