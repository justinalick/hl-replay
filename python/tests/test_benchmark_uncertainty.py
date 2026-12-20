"""Check the historical volume ratios and reproduce the published bootstrap."""

import csv
import io
from collections import defaultdict

import pytest
from hl_replay import benchmark


def test_paired_day_intervals(tmp_path):
    report = benchmark("uncertainty")
    assert report["draws"] == 10_000
    assert report["seed"] == 42
    assert len(report["dates"]) == 10
    assert set(report["by_coin"]) == {"BTC", "ETH", "SOL"}
    hours = list(csv.DictReader(io.StringIO(benchmark())))
    for coin, group in [(None, report["overall"]), *report["by_coin"].items()]:
        selected = [h for h in hours if coin is None or h["coin"] == coin]
        assert len(selected) == group["hours"] == (120 if coin is None else 40)
        assert group["days"] == 10
        expected = sum(float(h["predicted"]) for h in selected) / sum(float(h["actual"]) for h in selected)
        assert group["ratio"] == pytest.approx(expected)

    # Reproduce overall percentile endpoints independently of the Rust sampler.
    daily = defaultdict(lambda: [0.0, 0.0])
    for row in hours:
        totals = daily[int(row["date"])]
        totals[0] += float(row["predicted"])
        totals[1] += float(row["actual"])
    assert sorted(daily) == report["dates"]
    pairs = [daily[date] for date in sorted(daily)]
    state = report["seed"]
    mask = (1 << 64) - 1
    ratios = []
    for _ in range(report["draws"]):
        predicted = actual = 0.0
        for _ in pairs:
            state = (state + 0x9E3779B97F4A7C15) & mask
            z = ((state ^ (state >> 30)) * 0xBF58476D1CE4E5B9) & mask
            z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & mask
            p, a = pairs[(z ^ (z >> 31)) % len(pairs)]
            predicted += p
            actual += a
        ratios.append(predicted / actual)
    ratios.sort()
    assert report["overall"]["interval_95"] == pytest.approx([ratios[249], ratios[9749]])
    with pytest.raises(ValueError):
        benchmark("uncertainty", directory=tmp_path)
