"""An empty price level in a chunk still has a numeric column type."""

import json

import polars as pl
from polars.testing import assert_frame_equal

import hyperghost as hg


def test_one_sided_blocks_can_be_concatenated(tmp_path):
    checkpoints = [tmp_path / name for name in ("start", "end")]
    for path in checkpoints:
        path.write_text(json.dumps([["X", [[], []]]]))
    diffs, fills = tmp_path / "diffs", tmp_path / "fills"
    with diffs.open("w") as d, fills.open("w") as f:
        for i, (oid, side, price) in enumerate([(1, "B", "10"), (2, "A", "11"),
                                                (1, "B", "10"), (2, "A", "11")], 1):
            row = dict(block_number=i, block_time=f"2026-01-01T00:00:0{i}.0", local_time="x")
            change = {"new": {"sz": "1"}} if i < 3 else "remove"
            event = dict(user="u", coin="X", side=side, oid=oid, px=price, raw_book_diff=change)
            print(json.dumps(dict(row, events=[event])), file=d)
            print(json.dumps(dict(row, events=[])), file=f)
    replay = hg.NodeReplay(diffs, fills, checkpoints, "X", 2, heights=[0, 4])
    joined = pl.concat(list(replay.blocks(depth=2, chunk_blocks=1)))
    assert_frame_equal(joined, replay.top_of_book(depth=2))
    assert joined["ask_px_0"].to_list() == [None, 11.0, 11.0, None]
    assert joined["bid_sz_1"].dtype == pl.Float64
