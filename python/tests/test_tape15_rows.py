"""Order flow reads only the event fields needed for each observation."""
import polars as pl

from hyperghost.order_flow import from_replay


class Tape:
    def __init__(self, chunks):
        self.chunks = chunks

    def event_chunks(self):
        yield from self.chunks

    def blocks(self, depth):
        yield pl.DataFrame({
            "ts_ns": [1, 2, 2], "bid_px_0": [10, 10, 10], "bid_sz_0": [1, 3, 3],
            "ask_px_0": [11, 11, 11], "ask_sz_0": [5, 8, 1],
        })


class Named:
    def __init__(self, rows):
        self.rows = rows
        self.columns = list(rows[0])

    def iter_rows(self, *, named):
        assert named
        return iter(self.rows)


def test_projection_across_split_groups_and_both_adapter_shapes():
    frame = pl.DataFrame({
        "remove_reason": [None, None, "cancel", None, "unknown"],
        "height": [1, 2, 2, 2, 3],
        "kind": ["fill", "add", "remove", "add", "remove"],
        "unneeded": [0, 1, 2, 3, 4],
        "side": ["ask", "ask", "bid", "bid", "ask"],
        "ts_ns": [1, 2, 2, 2, 2],
        "size_after": [0, 3, None, 2, None],
    })
    rows = list(from_replay(Tape([frame]), depth=1))
    assert rows == list(from_replay(Tape([frame[:2], frame[2:]]), depth=1))
    assert rows == list(from_replay(Tape([Named(frame.to_dicts())]), depth=1))
    assert [r["cancel_pressure"] for r in rows] == [0, -1, 0]
    assert [r["unknown_removals"] for r in rows] == [0, 0, 1]
    assert [r["replenishment_per_s"] for r in rows] == [None, 5e9, None]
