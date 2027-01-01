"""Compute top-of-book features in full-width units."""

import polars as pl
import pytest
from hyperghost.research import tables


class Tape:
    _coin = "TEST"

    def __init__(self, dtype, lo=10, hi=20):
        self.dtype, self.lo, self.hi = dtype, lo, hi

    def top_of_book(self):
        def column(*values):
            return pl.Series(values, dtype=self.dtype)

        x, y = self.lo, self.hi
        return pl.DataFrame({
            "block": range(4), "ts_ns": range(1, 5),
            "bid_px_0": column(x, x, y, None), "ask_px_0": column(y, y, x, y),
            "bid_sz_0": column(x, y, 0, None), "ask_sz_0": column(y, x, 0, y),
        })

    def events(self):
        return pl.DataFrame({
            "ts_ns": range(1, 5), "seq": range(4), "height": range(4),
            "oid": range(4), "side": ["ask"] * 4, "kind": ["add"] * 4,
            "size_before": [None] * 4, "size_after": [1] * 4,
            "remove_reason": [None] * 4,
        })

    def book_at(self, *, time_ns):
        return pl.DataFrame(schema={"oid": pl.Int64, "sz": pl.Float64})


@pytest.mark.parametrize("dtype", [pl.UInt16, pl.Int16, pl.UInt64, pl.Float64])
def test_price_and_depth_features_are_independent_of_storage_type(dtype):
    features, _ = tables(Tape(dtype))
    assert features["imbalance"].to_list() == [-1 / 3, 1 / 3, None, None]
    assert features["spread_bps"].to_list() == [20000 / 3, 20000 / 3, None, None]
    assert features["bid_sz_0"].dtype == features["ask_px_0"].dtype == dtype


def test_preserve_one_unit_difference_and_full_denominator():
    lo = 2**63
    features, _ = tables(Tape(pl.UInt64, lo, lo + 1))
    assert features["imbalance"][0] == -1 / (2 * lo + 1)
    assert features["spread_bps"][0] == 20000 / (2 * lo + 1)
