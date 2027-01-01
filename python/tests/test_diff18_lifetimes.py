"""Compare size thresholds on the displayed lot grid."""

from decimal import Inexact, localcontext

import polars as pl
from hyperghost import metrics


class Tape:
    def book_at(self, *, time_ns):
        return pl.DataFrame()

    def events(self):
        # The first partial fill is from the SOL recording. Reuse the
        # ID to check that multiple partial fills start a fresh total.
        return pl.DataFrame({
            "ts_ns": range(7), "seq": range(7), "oid": [636698151811] * 7,
            "side": ["ask"] * 7, "px": [53.87] * 7,
            "kind": ["add", "fill", "remove", "add", "fill", "resize", "fill"],
            "size_before": [None, 135.07, None, None, 0.3, 0.2, 0.4],
            "size_after": [135.07, 135.06, None, 0.3, 0.2, 0.4, 0.2],
            "remove_reason": [None, None, "cancel", None, None, None, None],
        })


def test_one_lot_meets_threshold_and_partials_share_one_rounding():
    with localcontext() as ctx:
        ctx.prec = 2
        ctx.traps[Inexact] = True
        rows = metrics.order_lifetimes(Tape())
    assert rows["filled"].to_list() == [0.01, 0.30]
    assert rows["end"].to_list() == ["cancel", "open"]


def test_adapter_preserves_float32_lots_and_nonfinite_values():
    from math import isnan

    class FloatTape(Tape):
        def events(self):
            return pl.DataFrame({
                "seq": range(6), "ts_ns": range(6), "oid": [1, 1, 2, 2, 3, 3],
                "kind": ["add", "fill"] * 3, "side": ["ask"] * 6, "px": [100] * 6,
                "size_before": [None, 135.06, None, float("inf"), None, float("nan")],
                "size_after": [135.06, 135.05, float("inf"), float("inf"), 1.0, 0.0],
                "remove_reason": [None] * 6,
            }, schema_overrides={"size_before": pl.Float32, "size_after": pl.Float32})

        def top_of_book(self):
            return pl.DataFrame({"ts_ns": [1], "bid_px_0": [99], "ask_px_0": [101]})

    values = metrics.order_lifetimes(FloatTape())["filled"].to_list()
    assert values[0] == 0.01
    assert isnan(values[1]) and isnan(values[2])
