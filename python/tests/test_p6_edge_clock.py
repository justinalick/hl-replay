"""The July day bucket may move, but the funding and latency clocks must not."""

import pytest
from test_data import RECORD
from test_july_2026_hours import T0, pieces, window, write  # noqa: F401

import hyperghost
from hyperghost import backtest


class OpenAtStart(hyperghost.Strategy):
    def on_start(self, ctx):
        ctx.submit("bid", 100000, 0.01, "ioc")


def test_edge_funding_and_latency_use_original_clock(tmp_path, pieces):  # noqa: F811
    # Move the bundled hour to July. Two blocks precede the nominal
    # midnight by fractions of a second. A third arrives just after it.
    midnight = int(T0.timestamp()) * 10**9
    offset = midnight - 1764547200 * 10**9
    shifted = dict(pieces)
    shifted["order_statuses"] = [
        (t, RECORD.pack(t + offset, *RECORD.unpack(row)[1:]))
        for t, row in pieces["order_statuses"]
    ]
    shifted["trades"] = [
        (t, row.replace(b"2025-11-30", b"2026-07-18").replace(b"2025-12-01", b"2026-07-19"))
        for t, row in pieces["trades"]
    ]
    dest = write(tmp_path, shifted, 1)
    config = dict(strategy=__name__ + ":OpenAtStart", windows=[window(dest, 0, 1)], latencies=[1, 3])
    rate = dict(time=midnight // 10**6, fundingRate=0.001)
    result = backtest.break_even(dict(config, funding={"BTC": [rate]}), workers=1)
    early, late = result["rows"]
    assert early["windows"][0]["fills"] == 1
    assert late["windows"][0]["funding"] == 0
    assert early["windows"][0]["funding"] == pytest.approx(-0.01 * 90325.5 * 0.001)
    stamps = sorted({t for t, _ in pieces["book_diffs"]})
    assert early["delay_ms"] == pytest.approx((stamps[-1] - stamps[0]) / 1e6 / (len(stamps) - 1))
    assert early["days"] == 1
    unpaid = backtest.break_even(config, workers=1)
    assert [r["windows"][0]["unpaid_funding_hours"] for r in unpaid["rows"]] == [1, 0]
