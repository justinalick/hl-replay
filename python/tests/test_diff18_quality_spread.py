"""Compute the ratio before the time weight can overflow."""

from fractions import Fraction
from math import nextafter

import polars as pl
import pytest
from hyperghost.research import quality


@pytest.mark.parametrize("bid,ask", [
    (1e290, 2e290),
    (1e308, 1.5e308),
    (1e308, nextafter(1e308, float("inf"))),
    (float(2**53), 2**53 + 1),
    (2**53 + 3, float(2**53 + 4)),
    (9.0, 11.0),
])
@pytest.mark.parametrize("frame", [True, False])
def test_weighted_spread_preserves_nonzero_ticks(bid, ask, frame):
    class Tape:
        _coin = "TEST"

        def top_of_book(self):
            return pl.DataFrame(self.to_dicts()) if frame else self

        def to_dicts(self):
            return [dict(ts_ns=t, bid_px_0=bid, ask_px_0=ask) for t in (0, 10**18)]

        def cost(self, *args, **kwargs):
            return {"mid": None}

    report = quality(Tape(), budget=1, max_age_ms=10**12)
    x, y = Fraction(bid), Fraction(ask)
    assert report["coverage_ns"]["valid"] == 10**18
    assert report["spread_bps"] == pytest.approx(float(20000 * (y - x) / (x + y)), abs=0)
