"""One schema across chunks, including unsigned order IDs and clocks."""

import json

import polars as pl
from polars.testing import assert_frame_equal
import pytest

import hyperghost as hg


def recording(tmp_path, first, times, *, jump=False):
    checkpoints = [tmp_path / name for name in ("start", "end")]
    for path in checkpoints:
        path.write_text(json.dumps([["X", [[], []]]]))
    diffs, fills = tmp_path / "diffs", tmp_path / "fills"
    with diffs.open("w") as d, fills.open("w") as f:
        for i, (oid, stamp) in enumerate(zip((first, 2, first, 2), times), 1):
            row = dict(block_number=i, block_time=stamp, local_time="x")
            change = {"new": {"sz": "1"}} if i < 3 else "remove"
            if i == 2 and jump:
                change["new"]["insertBefore"] = first
            event = dict(user="u", coin="X", side="B", oid=oid, px="10", raw_book_diff=change)
            print(json.dumps(dict(row, events=[event])), file=d)
            print(json.dumps(dict(row, events=[])), file=f)
    return hg.NodeReplay(diffs, fills, checkpoints, "X", 2, heights=[0, 4])


@pytest.mark.parametrize("raw", [False, True])
@pytest.mark.parametrize("first", [2**63 - 1, 2**64 - 1])
@pytest.mark.parametrize("jump", [False, True])
def test_order_ids_across_chunks(tmp_path, first, jump, raw, monkeypatch):
    if raw:
        monkeypatch.setattr(hg, "_RAW_ROWS", 1)
    replay = recording(tmp_path, first, [f"2026-01-01T00:00:0{i}.0" for i in range(4)], jump=jump)
    chunks = pl.concat(list(replay.event_chunks(1)))
    assert_frame_equal(chunks, next(replay.event_chunks(4)))
    assert chunks["oid"].to_list() == [first, 2, first, 2]
    assert chunks["insert_before"].to_list() == [None, first if jump else None, None, None]
    assert chunks["oid"].dtype == (pl.UInt64 if first >= 2**63 else pl.Int64)
    assert chunks["insert_before"].dtype == (pl.UInt64 if jump and first >= 2**63 else pl.Int64)


@pytest.mark.parametrize("blocks", [False, True])
def test_window_spanning_signed_nanosecond_limit(tmp_path, blocks):
    times = [f"2262-04-11T23:47:16.85477580{i}" for i in (6, 7, 8, 9)]
    replay = recording(tmp_path, 1, times)

    def iterator(size):
        return replay.blocks(chunk_blocks=size) if blocks else replay.event_chunks(size)

    chunks = pl.concat(list(iterator(1)))
    assert_frame_equal(chunks, next(iterator(4)))
    assert chunks["ts_ns"].to_list() == list(range(2**63 - 2, 2**63 + 2))
