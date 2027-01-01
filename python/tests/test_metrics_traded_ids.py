"""Generation labels are needed only for orders that traded."""

import polars as pl
import pytest

from hyperghost import metrics


@pytest.mark.parametrize("repeat", [False, True])
def test_traded_orders_include_seed_and_split_reused_ids(repeat):
    # The first trade belongs to the seed. The second bid and the ask
    # trade after two unfilled lifetimes, at the same timestamp.
    rows = [
        (7, "bid", "fill", None),
        (7, "bid", "remove", "fill"),
        (42, "ask", "add", None),
        (42, "ask", "remove", "system_cancel"),
        (43, "bid", "add", None),
        (43, "bid", "remove", "unknown"),
    ]
    for i, side in enumerate(("bid", "ask"), 8):
        oid = 7 if repeat else i
        rows.extend([(oid, side, "add", None), (oid, side, "fill", None)])
        if repeat:
            rows.append((oid, side, "fill", None))
        rows.append((oid, side, "remove", "cancel"))
    frame = pl.DataFrame(rows, orient="row", schema=["oid", "side", "kind", "remove_reason"])
    result = metrics._ctf(frame.with_columns(pl.lit(10).alias("ts_ns")))
    assert result.rows() == [
        ("bid", 2, 2, 0, 2, 2 + int(repeat), 1.0),
        ("ask", 2, 1, 1, 1, 1 + int(repeat), 1.0),
    ]


def test_side_without_trades_keeps_its_cancel_counts():
    events = pl.DataFrame({"side": ["bid", "bid"], "kind": ["add", "remove"],
                           "oid": [3, 3], "remove_reason": [None, "cancel"]})
    assert metrics._ctf(events).rows() == [
        ("bid", 1, 1, 0, 0, 0, None),
        ("ask", 0, 0, 0, 0, 0, None),
    ]


def test_repeated_fills_preserve_unsigned_order_ids():
    events = pl.DataFrame({
        "side": ["bid"] * 3, "kind": ["add", "fill", "fill"],
        "oid": pl.Series([2**64 - 1] * 3, dtype=pl.UInt64),
        "remove_reason": pl.Series([None] * 3, dtype=pl.String),
    })
    assert metrics._ctf(events).row(0) == ("bid", 1, 0, 0, 1, 2, 0.0)
