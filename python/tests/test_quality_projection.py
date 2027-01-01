import polars as pl
import pytest

from hyperghost.research import quality


def test_project_spread_with_integer_clocks_and_missing_depth(monkeypatch):
    start = 2**63 + 1
    frame = pl.DataFrame({"ts_ns": [start + i for i in (0, 10, 15, 15, 25)],
                          "bid_px_0": [9, None, 12, 11, 10],
                          "ask_px_0": [11, None, 11, 13, 10], "other": list(range(5))})

    class Tape:
        _coin = "X"

        def top_of_book(self):
            return frame

        def cost(self, *args, **kwargs):
            return {"mid": "10"}

    def no_dicts(self):
        raise AssertionError("exported all depth rows")

    monkeypatch.setattr(pl.DataFrame, "to_dicts", no_dicts)
    result = quality(Tape(), budget=10, samples=2, max_age_ms=0.000008)
    assert result["coverage_ns"] == {"valid": 16, "invalid": 5, "stale": 4}
    assert result["spread_bps"] == pytest.approx((2000 + 20000 / 12) / 2)
