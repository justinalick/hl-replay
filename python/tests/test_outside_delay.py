"""Inferred receipt times have the same range as explicit feed times."""

import polars as pl
import pytest

from hyperghost import outside


@pytest.mark.parametrize("delay", [1, 8_000_000_000_000, 1e308, 10**400])
def test_feed_rejects_late_receipt_before_timestamp_arithmetic(delay):
    # The latest exchange time need not be the last row.
    quotes = pl.DataFrame({"exch_ns": [4 * 10**18 - 1_000_000, 1_700_000_000_000_000_000]})
    with pytest.raises(ValueError, match="recv_ns|delay_ms"):
        outside.Feed(quotes, delay_ms=delay)


def test_feed_accepts_last_valid_nanosecond():
    frame = pl.DataFrame({"exch_ns": [4 * 10**18 - 1_000_001]})
    assert outside.Feed(frame, delay_ms=1).delay_p50_ms == 1
