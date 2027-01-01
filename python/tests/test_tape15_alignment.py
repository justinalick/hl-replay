"""Each coin-active block needs exactly one matching event group."""
import polars as pl
import pytest

from hyperghost.order_flow import from_replay


class Tape:
    def __init__(self, heights, times):
        self.heights, self.times = heights, times

    def event_chunks(self):
        for height in self.heights:
            yield pl.DataFrame({
                "height": [height], "ts_ns": [8], "side": ["ask"], "kind": ["remove"],
                "size_after": [None], "remove_reason": ["cancel"],
            })

    def blocks(self, depth):
        for t in self.times:
            yield pl.DataFrame({
                "ts_ns": [t], "bid_px_0": [1], "bid_sz_0": [4], "ask_px_0": [2], "ask_sz_0": [5],
            })


@pytest.mark.parametrize("heights,times", [
    ([2], []), ([2, 3], [8]), ([], [8]), ([2], [8, 8]), ([2], [9]),
])
def test_incomplete_stream(heights, times):
    with pytest.raises(ValueError, match="misaligned"):
        list(from_replay(Tape(heights, times), 1))


def test_tied_clocks_and_group_split_across_chunks():
    out = list(from_replay(Tape([2, 2, 3], [8, 8]), 1))
    assert [row["cancel_pressure"] for row in out] == [2, 1]
    assert list(from_replay(Tape([], []), 1)) == []
