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
