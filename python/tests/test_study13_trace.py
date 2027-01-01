"""Book snapshots are only needed for live timestamps and unknown starting sizes."""

import polars as pl

from hyperghost.research import explain_order


class Tape:
    _coin = "X"

    def __init__(self, rows):
        self.rows = rows
        self.calls = []

    def events(self):
        return pl.DataFrame(self.rows, orient="row",
                            schema=["ts_ns", "kind", "size_after", "remove_reason"]).with_columns(oid=pl.lit(7))

    def book_at(self, *, time_ns):
        self.calls.append(time_ns)
        ids = [] if time_ns == self.rows[-1][0] else [7]
        return pl.DataFrame({"oid": ids, "sz": [5] * len(ids), "size_ahead": [3] * len(ids)})


def test_only_live_timestamp_needs_a_book():
    tape = Tape([(1, "add", 5, None), (1, "fill", 3, None), (2, "fill", 2, None),
                 (2, "remove", None, "cancel")])
    trace = explain_order(tape, 7, cancel_ns=2)
    assert trace["filled"] == 3 and trace["remaining"] == 0
    assert trace["cancel_effective_ns"] == 2
    assert [e["ahead_end_of_timestamp"] for e in trace["events"]] == [3, 3, None, None]
    assert tape.calls == [1]


def test_checkpoint_fill_still_needs_starting_size():
    tape = Tape([(1, "remove", None, "fill")])
    trace = explain_order(tape, 7, cancel_ns=1)
    assert trace["filled"] == 5
    assert trace["events"][0]["cancel_relation"] == "same_clock_tick"
    assert tape.calls == [0]
