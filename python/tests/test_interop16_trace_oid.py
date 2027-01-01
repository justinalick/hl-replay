"""Trace the same exchange IDs accepted by the sent-order log."""

import polars as pl
import pytest
from hyperghost.research import explain_order


class Tape:
    _coin = "TEST"
    oid = 2**53 + 1

    def events(self):
        return pl.DataFrame({
            "ts_ns": [1, 2], "kind": ["add", "add"],
            "oid": pl.Series([1, self.oid], dtype=pl.UInt64),
            "size_after": [5, 8], "remove_reason": [None, None],
        })

    def book_at(self, *, time_ns):
        return self.events().select("oid", pl.col("size_after").alias("sz")).with_columns(
            size_ahead=pl.lit(0)
        )


def test_integral_float_cannot_select_a_different_order():
    tape = Tape()
    assert not explain_order(tape, float(2**53))["matched"]
    assert explain_order(tape, 1.0)["remaining"] == 5
    expected = explain_order(tape, tape.oid)
    assert expected["remaining"] == 8
    assert explain_order(tape, str(tape.oid)) == expected


@pytest.mark.parametrize("oid", [True, False, 1.5])
def test_invalid_order_id_is_rejected(oid):
    with pytest.raises(ValueError, match="oid"):
        explain_order(Tape(), oid)
