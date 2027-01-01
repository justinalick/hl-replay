"""A broken quote cannot contaminate a later valid spread."""

import polars as pl
import pytest
from hyperghost.research import quality


@pytest.mark.parametrize("bid,ask", [
    (-1.0, 1.0), (-1.0, 2.0), (1.0, float("inf")), (float("-inf"), 2.0),
    (float("nan"), 2.0), (0.0, 1.0), (None, 1.0), (1.0, 1.0), (2.0, 1.0),
])
def test_invalid_quotes_do_not_count_as_fresh_or_stale(bid, ask):
    class Tape:
        _coin = "TEST"

        def top_of_book(self):
            return pl.DataFrame({
                "ts_ns": [0, 7, 12],
                "bid_px_0": [bid, 9.0, 9.0], "ask_px_0": [ask, 11.0, 11.0],
            })

        def cost(self, *args, **kwargs):
            return {"mid": None}

    report = quality(Tape(), budget=1, max_age_ms=0.000004)
    assert report["coverage_ns"] == {"invalid": 7, "valid": 4, "stale": 1}
    assert report["spread_bps"] == 2000
