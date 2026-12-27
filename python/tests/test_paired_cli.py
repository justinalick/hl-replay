"""Check matched policy comparisons through both public Python entry points."""

import json
import subprocess
import sys

import hyperghost as h
import pytest
from hyperghost.policies import paired


def _cli(options):
    return subprocess.check_output(
        [
            sys.executable,
            "-m",
            "hyperghost",
            "paired",
            "--fixture",
            "BTC",
            "--options",
            json.dumps(options),
        ],
        text=True,
    )


def test_paired_cli_contrasts_match_api_and_preserve_default():
    options = dict(
        side="buy", size=0.003, limit=90500, taker_bps=3, windows=[[30, 60], [31, 61]]
    )
    default = _cli(options)
    report = json.loads(_cli(dict(options, contrasts=True)))
    replay = h.OxfordReplay(*h.fixture_paths())
    assert report == paired(replay, contrasts=True, **options)

    contrasts = report.pop("contrasts")
    assert set(report) == {"runs", "summary"}
    assert default == json.dumps(report, allow_nan=False) + "\n"
    rows = [run["rows"] for run in report["runs"]]
    assert [c["arm_index"] for c in contrasts] == [1, 2, 3]
    assert rows[0][3]["policy"] == "passive"
    assert rows[0][3]["filled"] == 0
    assert contrasts[2]["deltas_bps"][0] == pytest.approx(3.61, abs=0.01)
    assert contrasts[2]["wins_when_incomplete"] >= 1
    for i, contrast in enumerate(contrasts, 1):
        assert contrast["policy"] == rows[0][i]["policy"]
        assert contrast["rate_bps"] == rows[0][i]["rate_bps"]
        differences = [r[0]["shortfall_bps"] - r[i]["shortfall_bps"] for r in rows]
        assert contrast["deltas_bps"] == differences
        assert contrast["mean_bps"] == sum(differences) / len(differences)
        assert contrast["median_bps"] == min(differences)
        assert contrast["wins"] == sum(d > 1e-9 for d in differences)
        assert contrast["ties"] == sum(abs(d) <= 1e-9 for d in differences)
        assert contrast["losses"] == sum(d < -1e-9 for d in differences)
        assert contrast["ioc_incomplete"] == sum(r[0]["residual"] > 0 for r in rows)
        assert contrast["alternative_incomplete"] == sum(
            r[i]["residual"] > 0 for r in rows
        )
        assert contrast["wins_when_incomplete"] == sum(
            d > 1e-9 and r[i]["residual"] > 0 for d, r in zip(differences, rows)
        )


@pytest.mark.parametrize("invalid", ["false", 1, None])
def test_paired_rejects_nonboolean_contrasts(invalid):
    with pytest.raises(ValueError, match="contrasts must be a boolean"):
        paired(None, [(30, 60)], contrasts=invalid)
