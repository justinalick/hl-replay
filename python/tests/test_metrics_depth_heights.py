"""Depth survival uses the same block boundaries as the replay."""

import json

import polars as pl
import pytest

import hyperghost as hg
from hyperghost import metrics


@pytest.mark.parametrize("native", [True, False])
def test_one_block_survival_across_equal_timestamps(tmp_path, native):
    # The first two heights add one bid each at the same time. Each of
    # the next two heights removes the oldest bid.
    def stream(name, changes):
        path = tmp_path / name
        with path.open("w") as out:
            for height, oid in enumerate((1, 2, 1, 2), 1):
                change = {"new": {"sz": "1"}} if height <= 2 else "remove"
                diff = dict(user="u", coin="X", side="B", oid=oid, px="10", raw_book_diff=change)
                row = dict(block_number=height, block_time=f"2026-01-01T00:00:0{max(2, height)}.0",
                           local_time="x", events=[diff] if changes else [])
                print(json.dumps(row), file=out)
        return path

    checkpoints = [tmp_path / name for name in ("start", "end")]
    for path in checkpoints:
        path.write_text(json.dumps([["X", [[], []]]]))
    replay = hg.NodeReplay(stream("diffs", True), stream("fills", False),
                           checkpoints, "X", 2, heights=[0, 4])
    times = replay.top_of_book()["ts_ns"].to_list()
    assert len(times) == 4 and times[0] == times[1]

    class Wrapper:
        events = replay.events
        book_at = replay.book_at

    result = metrics.depth_survival(replay if native else Wrapper(), blocks=1)
    bids = result.filter(pl.col("side") == "bid")
    assert bids.select("block", "ts_ns", "depth", "surviving", "share").rows() == [
        (0, times[0], 1, 1, 1),
        (1, times[1], 2, 1, 0.5),
        (2, times[2], 1, 0, 0),
    ]
