"""The decimal size of a print is the visible decrease, even after a resize."""
from decimal import localcontext

import polars as pl

from hyperghost.research import explain_order


class Tape:
    _coin = "X"

    def events(self):
        return pl.DataFrame({
            "oid": [1] * 5, "ts_ns": [1, 2, 3, 3, 3],
            "kind": ["add", "fill", "resize", "fill", "remove"],
            "size_after": [90.95, 45.9, 0.3, 0.2, None],
            "remove_reason": [None] * 4 + ["cancel"],
        })

    def book_at(self, *, time_ns):
        if time_ns in (1, 2):
            return pl.DataFrame({"oid": [1], "sz": [90.95 if time_ns == 1 else 45.9],
                                 "size_ahead": [0]})
        return pl.DataFrame(schema={"oid": pl.Int64, "sz": pl.Float64, "size_ahead": pl.Int64})


def test_print_sizes_and_filled_total_follow_displayed_units():
    with localcontext() as ctx:
        ctx.prec = 2
        trace = explain_order(Tape(), 1)
    assert [e["executed"] for e in trace["events"] if e["kind"] == "fill"] == [45.05, 0.1]
    assert trace["filled"] == 45.15
    assert trace["remaining"] == 0


def test_whole_fills_keep_the_source_numeric_type():
    for dtype, expected in ((pl.Int64, int), (pl.Float64, float)):
        class Whole(Tape):
            def events(self):
                return super().events().with_columns(
                    size_after=pl.Series([5, 4, 3, 1, None], dtype=dtype)
                )

        row = explain_order(Whole(), 1)
        assert row["filled"] == 3 and type(row["filled"]) is expected
        assert type(row["events"][1]["executed"]) is expected
