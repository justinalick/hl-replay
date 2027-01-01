"""Empty checkpoints and terminal books keep the types of populated snapshots."""

import json

import polars as pl
import pytest

import hyperghost as hg
from hyperghost.research import tables


@pytest.fixture
def sparse(tmp_path):
    checkpoints = [tmp_path / name for name in ("start", "end")]
    for path in checkpoints:
        path.write_text(json.dumps([["X", [[], []]]]))
    diffs, fills = tmp_path / "diffs", tmp_path / "fills"
    with diffs.open("w") as d, fills.open("w") as f:
        for i, oid in enumerate((1, 2, 1, 2), 1):
            row = dict(block_number=i, block_time=f"2026-01-01T00:00:0{i}.0", local_time="x")
            change = {"new": {"sz": "1"}} if i <= 2 else "remove"
            event = dict(user="u", coin="X", side="B" if oid == 1 else "A",
                         oid=oid, px=str(9 + oid), raw_book_diff=change)
            print(json.dumps(dict(row, events=[event])), file=d)
            print(json.dumps(dict(row, events=[])), file=f)
    return hg.NodeReplay(diffs, fills, checkpoints, "X", 2, heights=[0, 4])


@pytest.mark.parametrize("method", ["book_at", "l2_at"])
def test_snapshot_schema_survives_empty_books(sparse, method):
    read = getattr(sparse, method)
    frames = [read(block=i) for i in range(5)]
    assert [len(frame) for frame in frames] == [0, 1, 2, 1, 0]
    assert all(frame.schema == frames[2].schema for frame in frames)
    assert pl.concat(frames).height == 4


def test_empty_seed_allows_forward_labels_without_fabricating_marks(sparse):
    features, labels = tables(sparse, horizon_ms=1000, tolerance_ms=0)
    assert features["signed_taker_size"].to_list() == [0, 0, 0, 0]
    assert features["mid"].to_list() == [None, 10.5, None, None]
    assert labels["future_mid"].to_list() == [10.5, None, None, None]
    assert labels["return_bps"].null_count() == 4
