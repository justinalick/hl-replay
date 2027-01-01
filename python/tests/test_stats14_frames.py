"""Metric reports must preserve the full recording clock and order ID."""

import polars as pl
import pytest

from hyperghost import metrics


@pytest.mark.parametrize("ts, oid", [
    (2**63 - 1, 2**63 - 1), (2**63, 4), (1, 2**64 - 1), (2**64 - 1, 2**63),
])
def test_wide_markout_fields_only_widen_when_needed(ts, oid):
    top = pl.DataFrame({"ts_ns": pl.Series([ts], dtype=pl.UInt64), "bid_px_0": [3.0], "ask_px_0": [5.0]})
    fills = [(0, 1, "bid", 4.0, 1.0)] * 105 + [(ts, oid, "ask", 5.0, 2.0)]
    result = metrics._markout_rows(fills, top, [1])
    assert result.row(-1) == (ts, oid, "ask", 5.0, 2.0, 1.0, None, None)
    assert result["ts_ns"].dtype == (pl.UInt64 if ts >= 2**63 else pl.Int64)
    assert result["oid"].dtype == (pl.UInt64 if oid >= 2**63 else pl.Int64)


@pytest.mark.parametrize("ts", [2**63 - 1, 2**63, 2**64 - 1])
def test_depth_clock_retains_integer_precision(ts):
    row = (ts, 2, "bid", 4.0, 3.0)
    positional = metrics._survival_frame([row])
    named = metrics._survival_frame([dict(zip(positional.columns, row))])
    assert positional.equals(named)
    assert positional.row(0) == (*row, 0.75)
    assert positional["ts_ns"].dtype == (pl.UInt64 if ts >= 2**63 else pl.Int64)
