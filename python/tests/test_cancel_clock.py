import polars as pl
import pytest

from hyperghost.research import explain_order


class Tape:
    _coin = "X"
    stamp = 1_750_000_000_000_000_001

    def events(self):
        return pl.DataFrame({
            "ts_ns": [self.stamp], "kind": ["fill"], "oid": [1],
            "size_after": [1], "remove_reason": [None],
        })

    def book_at(self, *, time_ns):
        size = 2 if time_ns < self.stamp else 1
        return pl.DataFrame({"oid": [1], "sz": [size], "size_ahead": [0]})


def test_cancel_clock_cannot_round_a_later_send_to_before_the_print():
    tape = Tape()
    sent = tape.stamp + 1
    row = explain_order(tape, 1, cancel_ns=sent)
    assert row["events"][0]["cancel_relation"] == "sent_after_print"
    assert float(sent) < tape.stamp
    with pytest.raises(ValueError, match="cancellation time"):
        explain_order(tape, 1, cancel_ns=float(sent))
