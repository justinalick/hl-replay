"""The M9 family gets no test when the bootstrap cannot support inference."""
import json
import sys
from pathlib import Path

import pytest

np = pytest.importorskip("numpy")
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import m9_pooled as study


def estimate(rows, rng):
    return study.wild_t(np.array(rows), lambda x: x[..., 0] / x[..., 1], rng, 9999)


@pytest.mark.parametrize("rows", [[[1, 7]] * 7, [[0, 1], [1, 1]]])
def test_constant_jackknife_or_unbounded_critical_value(rows):
    rng = np.random.default_rng(0)
    result = estimate(rows, rng)
    assert result["value"] == sum(x for x, _ in rows) / sum(y for _, y in rows)
    assert result["lo"] is result["hi"] is result["p"] is None
    assert "no inference" in result["status"]
    json.dumps(result, allow_nan=False)
    with pytest.raises(SystemExit, match="fixed"):
        study.holm([result["p"], 0.01])
    # Skipping an estimate must not change the next planned test's weights.
    other = np.random.default_rng(0)
    other.integers(0, 6, size=(9999, len(rows)))
    assert other.random() == rng.random()


def test_close_but_distinct_delete_day_estimates_still_get_intervals():
    rows = [[1 + i * 1e-10, 7] for i in range(7)]
    result = estimate(rows, np.random.default_rng(0))
    assert result["lo"] < result["value"] < result["hi"]
    assert 0 < result["p"] <= 1
