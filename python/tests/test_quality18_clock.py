import polars as pl
import pytest

from hyperghost.research import quality


class Quotes:
    _coin = "TEST"

    def __init__(self, ticks, *, frame):
        self.ticks = ticks
        self.frame = frame

    def top_of_book(self):
        return pl.DataFrame(self.to_dicts()) if self.frame else self

    def to_dicts(self):
        return [
            {"ts_ns": t, "bid_px_0": None if i == 1 else 99.0, "ask_px_0": 101.0}
            for i, t in enumerate(self.ticks)
        ]

    def cost(self, *args, **kwargs):
        return {"mid": 100}


@pytest.mark.parametrize("frame", [True, False])
def test_reversed_clock_cannot_subtract_invalid_coverage(frame):
    # The final timestamp is later than the first. Only the middle reverses.
    with pytest.raises(ValueError, match="nondecreasing"):
        quality(Quotes([0, 100, 50, 150], frame=frame), budget=1)


@pytest.mark.parametrize("frame", [True, False])
def test_equal_clock_contributes_no_negative_or_duplicate_time(frame):
    report = quality(Quotes([0, 100, 100, 150], frame=frame), budget=1)
    assert report["duration_ns"] == 150
    assert report["coverage_ns"] == {"valid": 150, "invalid": 0, "stale": 0}
