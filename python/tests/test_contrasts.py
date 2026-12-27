"""Matched shortfall comparisons independent of the native simulator."""

import pytest
from hyperghost._contrasts import summarize_contrasts


def run(ioc, *costs):
    return {
        "rows": [
            {"policy": "ioc", "rate_bps": 0, "shortfall_bps": ioc, "residual": 0},
            *[
                {
                    "policy": "passive",
                    "rate_bps": 1,
                    "shortfall_bps": cost,
                    "residual": 0,
                }
                for cost in costs
            ],
        ]
    }


def test_contrast_is_not_difference_of_medians():
    # Both arms have a median of 100 bp, but the median paired saving is -1.
    runs = [run(0, 100), run(100, 0), run(101, 102)]
    assert summarize_contrasts(runs) == [
        {
            "arm_index": 1,
            "policy": "passive",
            "rate_bps": 1,
            "deltas_bps": [-100, 100, -1],
            "mean_bps": -1 / 3,
            "median_bps": -1,
            "wins": 1,
            "ties": 0,
            "losses": 2,
            "ioc_incomplete": 0,
            "alternative_incomplete": 0,
            "wins_when_incomplete": 0,
        }
    ]


def test_duplicate_rates_keep_their_positions_and_even_median_is_lower():
    a, b = summarize_contrasts([run(2, 1, 2), run(0, 0, 2)])
    assert (a["arm_index"], a["deltas_bps"], a["median_bps"]) == (1, [1, 0], 0)
    assert (b["arm_index"], b["deltas_bps"], b["median_bps"]) == (2, [0, -2], -2)
    assert (a["wins"], a["ties"], a["losses"]) == (1, 1, 0)
    assert (b["wins"], b["ties"], b["losses"]) == (0, 1, 1)


def test_rejects_unmatched_arms_and_missing_baseline():
    with pytest.raises(ValueError, match="no windows"):
        summarize_contrasts([])
    with pytest.raises(ValueError, match="match across windows"):
        summarize_contrasts([run(1, 2), run(2, 3, 4)])
    other = run(2, 3)
    other["rows"][1]["rate_bps"] = 2
    with pytest.raises(ValueError, match="match across windows"):
        summarize_contrasts([run(1, 2), other])
    other["rows"].reverse()
    with pytest.raises(ValueError, match="IOC"):
        summarize_contrasts([other])


@pytest.mark.parametrize("cost", [float("nan"), float("inf"), -1e308])
def test_rejects_nonfinite_difference(cost):
    with pytest.raises(ValueError, match="non-finite"):
        summarize_contrasts([run(1e308, cost)])


def test_split_fill_roundoff_is_a_tie_but_raw_savings_are_retained():
    gross = 90294 * 0.002
    split = 90294 * 0.00006 + 90294 * 0.00194
    delta = 10000 * (gross - split) / gross
    assert 0 < abs(delta) < 1e-9
    (result,) = summarize_contrasts([run(0, -delta)])
    assert (result["wins"], result["ties"], result["losses"]) == (0, 1, 0)
    assert result["deltas_bps"] == [delta]
    assert result["mean_bps"] == result["median_bps"] == delta


def test_inclusive_tie_boundary_and_incomplete_wins():
    runs = [run(d, 0) for d in (1e-9, -1e-9, 1.001e-9, -1.001e-9, 2)]
    runs[-1]["rows"][0]["residual"] = 1
    for window in runs[:-1]:
        window["rows"][1]["residual"] = 0.1
    (result,) = summarize_contrasts(runs)
    assert (result["wins"], result["ties"], result["losses"]) == (2, 2, 1)
    assert result["ioc_incomplete"] == 1
    assert result["alternative_incomplete"] == 4
    assert result["wins_when_incomplete"] == 1
