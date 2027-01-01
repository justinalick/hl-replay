"""Row and object prices can carry their own fixed-width arithmetic."""

import polars as pl
import pytest
from hyperghost.research import quality


class Tape:
    _coin = "TEST"

    def __init__(self, bid, ask, frame):
        self.bid, self.ask, self.frame = bid, ask, frame

    def top_of_book(self):
        if self.frame:
            return pl.DataFrame({
                "ts_ns": [0, 1],
                "bid_px_0": pl.Series([self.bid, self.bid], dtype=pl.Object),
                "ask_px_0": pl.Series([self.ask, self.ask], dtype=pl.Object),
            })
        return self

    def to_dicts(self):
        return [dict(ts_ns=t, bid_px_0=self.bid, ask_px_0=self.ask) for t in (0, 1)]

    def cost(self, *args, **kwargs):
        return {"mid": None}


@pytest.mark.parametrize("frame", [False, True])
def test_quality_promotes_small_float_prices_before_weighting(frame):
    np = pytest.importorskip("numpy")
    expected = quality(Tape(10.0, 20.0, False), budget=1)
    for dtype in (np.float16, np.float32):
        assert quality(Tape(dtype(10), dtype(20), frame), budget=1) == expected
