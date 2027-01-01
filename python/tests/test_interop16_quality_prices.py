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
def test_price_arithmetic_uses_full_integer_units(frame):
    np = pytest.importorskip("numpy")
    for bid, ask in [(np.uint16(10), np.uint16(20)), (np.int64(2**62), np.uint64(2**62 + 1))]:
        report = quality(Tape(bid, ask, frame), budget=1)
        left, right = int(bid), int(ask)
        assert report["coverage_ns"]["valid"] == 1
        assert report["spread_bps"] == 20_000 * (right - left) / (right + left)
        assert report == quality(Tape(left, right, False), budget=1)
