"""A flag in adapter prices is not an integer tick."""

import polars as pl
import pytest
from hyperghost.research import quality


@pytest.mark.parametrize("adapter", ["rows", "object", "frame"])
@pytest.mark.parametrize("side", ["bid", "ask"])
def test_boolean_quote_is_invalid(adapter, side):
    class Tape:
        _coin = "TEST"

        def top_of_book(self):
            if adapter == "rows":
                return self
            frame = pl.DataFrame(self.to_dicts())
            if adapter == "object":
                np = pytest.importorskip("numpy")
                flag = pl.Series(f"{side}_px_0", [np.bool_(True)] * 2, dtype=pl.Object)
                return frame.with_columns(flag)
            return frame

        def to_dicts(self):
            bid, ask = (True, 2) if side == "bid" else (0.5, True)
            return [dict(ts_ns=t, bid_px_0=bid, ask_px_0=ask) for t in (0, 5)]

        def cost(self, *args, **kwargs):
            return {"mid": None}

    report = quality(Tape(), budget=1)
    assert report["coverage_ns"] == {"invalid": 5}
    assert report["spread_bps"] is None
