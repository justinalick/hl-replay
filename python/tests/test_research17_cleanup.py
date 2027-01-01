"""A terminal removal can document an earlier print without adding another."""
import polars as pl
import pytest

from hyperghost.research import explain_order


class Tape:
    _coin = "X"

    def __init__(self, remaining, removed):
        self.remaining = remaining
        self.removed = removed

    def events(self):
        return pl.DataFrame({
            "oid": [1, 1, 1], "ts_ns": [1, 2, self.removed],
            "kind": ["add", "fill", "remove"], "size_after": [5, self.remaining, None],
            "remove_reason": [None, None, "fill"],
        })

    def book_at(self, *, time_ns):
        if 1 <= time_ns < self.removed:
            return pl.DataFrame({"oid": [1], "sz": [5 if time_ns == 1 else self.remaining],
                                 "size_ahead": [0]})
        return pl.DataFrame(schema={"oid": pl.Int64, "sz": pl.Int64, "size_ahead": pl.Int64})


@pytest.mark.parametrize("removed", [2, 4])
@pytest.mark.parametrize("remaining", [0, 1])
def test_cancel_relations_only_identify_executions(removed, remaining):
    row = explain_order(Tape(remaining, removed), 1, cancel_ns=3)
    assert row["filled"] == 5
    _, first, last = row["events"]
    assert first["cancel_relation"] == "sent_after_print"
    assert last["executed"] == remaining
    if remaining:
        assert last["cancel_relation"] == ("sent_before_print" if removed == 4 else "sent_after_print")
    else:
        assert "cancel_relation" not in last
