"""The explanation must refer to the resolution actually used."""

import pytest

from hyperghost import backtest


@pytest.mark.parametrize("seconds, repeat", [(1, 1), (3600, 1), (60, 2)])
def test_daily_disagreement_reports_the_effective_bucket_length(seconds, repeat):
    # The six daily drifts differ, but the short intervals show a gain.
    # Repeated observations force a second pass at double the width.
    pnl = {
        d * (86400 // seconds) + i: 1 + drift + 3 * (-1) ** (i // repeat)
        for d, drift in enumerate([-3, 3] * 3)
        for i in range(24 * repeat)
    }
    result = backtest._judge(pnl, seconds)
    assert result["low"] > 0 and result["day_low"] < 0 < result["day_high"]
    assert result["verdict"] == "unclear"
    assert result["bucket_s"] == repeat * seconds
    assert f"{repeat * seconds} s" in result["text"]
    assert "minute to minute" not in result["text"]
