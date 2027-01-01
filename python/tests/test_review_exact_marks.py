"""Compute signed differences before rounding mark prices or ratios."""

from decimal import localcontext
from fractions import Fraction

import hyperghost as h
import polars as pl
import pytest


def test_zero_effective_spread_on_both_sides_of_sol_trade():
    replay = h.NodeReplay(**h.node_fixture_paths())
    fills = [dict(coin="SOL", side=side, px="53.865", sz="1", fee="0",
                  feeToken="USDC", tid=i, oid=i, time=1797449166708)
             for i, side in enumerate(("B", "A"), 1)]
    groups = h.review(fills, replay=replay)["groups"]
    assert len(groups) == 2
    for group in groups:
        mark = group["marks"][0]
        # The preceding bid and ask are 53.861 and 53.869.
        assert mark["effective_spread_bps"] == 0
        assert mark["pre_mid"] == 53.865


@pytest.mark.parametrize("side, sign", [("B", 1), ("A", -1)])
def test_sub_float_price_gap_is_retained_in_both_ratios(side, sign):
    class Tape:
        _coin = "X"

        def top_of_book(self):
            return pl.DataFrame({"ts_ns": [0, 1_001_000_000],
                                 "bid_px_0": [999999999999] * 2,
                                 "ask_px_0": [1000000000001] * 2})

    px = "999999999999.999999999999"
    fill = dict(coin="X", side=side, px=px, sz="1", fee="0", feeToken="USDC",
                tid=1, oid=2, time=1)
    with localcontext() as ctx:
        ctx.prec = 4
        mark = h.review([fill], replay=Tape())["groups"][0]["marks"][0]
    assert mark["effective_spread_bps"] == float(Fraction(-sign * 20000, 10**24))
    assert mark["markout_bps"] == float(Fraction(sign * 10000, 10**24 - 1))


def test_invalid_quotes_have_no_mark():
    class Tape:
        _coin = "X"

        def top_of_book(self):
            return pl.DataFrame({"ts_ns": [0, 1_001_000_000],
                                 "bid_px_0": [float("nan"), 99.0],
                                 "ask_px_0": [101.0, float("nan")]})

    fill = dict(coin="X", side="B", px="100", sz="1", fee="0", feeToken="USDC",
                tid=1, oid=2, time=1)
    mark = h.review([fill], replay=Tape())["groups"][0]["marks"][0]
    assert mark["pre_mid"] is None and mark["future_mid"] is None
