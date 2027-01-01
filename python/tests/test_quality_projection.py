import polars as pl
import pytest

from hyperghost.research import quality


def test_project_spread_with_integer_clocks_and_missing_depth(monkeypatch):
    start = 2**63 + 1
    ticks = pl.Series("ts_ns", [start + i for i in (0, 10, 15, 15, 25)], dtype=pl.UInt64)
    frame = pl.DataFrame({"ts_ns": ticks,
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


def test_adapter_metadata_does_not_need_a_polars_schema():
    class Rows:
        def to_dicts(self):
            return [dict(ts_ns=2**63 + i, bid_px_0=9, ask_px_0=11, extra=value)
                    for i, value in [(0, 1), (20, object())]]

    class Tape:
        _coin = "X"

        def top_of_book(self):
            return Rows()

        def cost(self, *args, **kwargs):
            return {"mid": "10"}

    report = quality(Tape(), budget=10)
    assert report["duration_ns"] == 20
    assert report["spread_bps"] == 2000
