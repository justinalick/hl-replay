from decimal import localcontext

import polars as pl

from hyperghost.research import tables


class Quotes:
    _coin = "X"

    def top_of_book(self):
        # The first two quotes have the same midpoint on the SOL recording.
        # The next two have distinct mids that round to the same float.
        return pl.DataFrame({
            "block": range(5), "ts_ns": range(1, 6),
            "bid_px_0": [53.786, 53.787, 1e16, 1e16, None],
            "ask_px_0": [53.789, 53.788, 1e16 + 6, 1e16 + 8, 3.0],
            "bid_sz_0": [1, 1, 1, 1, None], "ask_sz_0": [1] * 5,
        })

    def events(self):
        return pl.DataFrame({
            "ts_ns": range(1, 6), "seq": range(5), "height": range(5),
            "oid": range(5), "side": ["ask"] * 5, "kind": ["add"] * 5,
            "size_before": [None] * 5, "size_after": [1] * 5,
            "remove_reason": [None] * 5,
        })

    def book_at(self, *, time_ns):
        return pl.DataFrame(schema={"oid": pl.Int64, "sz": pl.Float64})


def test_label_returns_use_unrounded_midpoints():
    with localcontext() as ctx:
        ctx.prec = 4
        features, labels = tables(Quotes(), horizon_ms=0.000001, tolerance_ms=0)
    assert labels["return_bps"][0] == 0
    assert features["mid"][0] == features["mid"][1] == 53.7875
    assert labels["return_bps"][2] == 10_000 / (10**16 + 3)
    assert labels["return_bps"].to_list()[-2:] == [None, None]
    assert labels["mark_ns"].to_list()[-2:] == [5, None]
    assert labels["return_bps"].dtype == pl.Float64
