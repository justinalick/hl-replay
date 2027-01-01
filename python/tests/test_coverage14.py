"""Coverage comparisons need finite intervals for every candidate."""
from pathlib import Path
import sys

import pytest

np = pytest.importorskip("numpy")
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import m9_coverage_sim as sim


def test_invalid_comparison_counted_before_choosing_method(monkeypatch, capsys):
    monkeypatch.setattr(sim, "load", lambda paths, h: np.ones((2, 8)))
    monkeypatch.setattr(sim, "hour_sd_of_d", lambda *a: 0.0)
    monkeypatch.setattr(sys, "argv", ["sim", "hour", "--truth-days", "2", "--reps", "2", "--boot", "20"])
    with np.errstate(all="ignore"), pytest.raises(SystemExit, match="no valid replications"):
        sim.main()
    assert "NaN" not in capsys.readouterr().err


def test_ordinary_comparison_stays_finite():
    rng = np.random.default_rng(0)
    days = rng.uniform(1, 3, size=(10, 8))
    for lo, hi in sim.intervals(days, rng, 999).values():
        assert np.isfinite(lo) and lo < hi and np.isfinite(hi)
