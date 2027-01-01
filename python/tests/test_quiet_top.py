"""Verified windows without coin updates have no top-of-book rows."""

import json

import polars as pl
import pytest

import hyperghost as hg


@pytest.mark.parametrize("depth", [0, 1, 3])
def test_quiet_top_has_requested_schema(tmp_path, depth):
    checkpoints = [tmp_path / name for name in ("start", "end")]
    for path in checkpoints:
        path.write_text(json.dumps([["X", [[], []]]]))
    stream = tmp_path / "empty-block"
    stream.write_text(json.dumps(dict(block_number=1, block_time="2026-01-01T00:00:01.0",
                                      local_time="x", events=[])) + "\n")
    replay = hg.NodeReplay(stream, stream, checkpoints, "X", 2, heights=[0, 1])
    assert not list(replay.blocks(depth))
    top = replay.top_of_book(depth)
    assert top.shape == (0, 8 + 4 * depth)
    assert top.schema["ts_ns"] == pl.Int64
    if depth:
        assert top.schema[f"ask_sz_{depth - 1}"] == pl.Float64
