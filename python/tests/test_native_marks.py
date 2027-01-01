"""Projected marks agree with the public book across data sources."""

import pytest

import hyperghost as hg
from hyperghost import backtest, kit


@pytest.mark.parametrize("coin", ["SOL", "xyz:GOLD", None])
def test_native_marks_match_public_book(coin):
    r = hg.NodeReplay(**hg.node_fixture_paths(coin)) if coin else hg.OxfordReplay(*hg.fixture_paths())
    frame = r.top_of_book()
    times = frame["ts_ns"].to_list()
    for previous in (None, 123.5):
        expected = kit._mids_from_top(frame, previous)
        assert r._session._marks(previous, True) == (times, expected)
        assert kit._mids(r, previous) == expected
        assert backtest._marks(r, previous) == (times, expected)
    r.top_of_book = lambda: frame.head(1)
    assert kit._mids(r) == kit._mids_from_top(frame.head(1), None)


def test_native_marks_carry_across_one_sided_and_empty_blocks(tmp_path):
    import json

    checkpoints = [tmp_path / n for n in ("start", "end")]
    for path in checkpoints:
        path.write_text(json.dumps([["X", [[], []]]]))
    diffs, fills = tmp_path / "diffs", tmp_path / "fills"
    with diffs.open("w") as d, fills.open("w") as f:
        for i, oid in enumerate((1, 2, 2, 1), 1):
            row = dict(block_number=i, block_time=f"2026-01-01T00:00:0{i}.0", local_time="x")
            change = {"new": {"sz": "1"}} if i < 3 else "remove"
            event = dict(user="u", coin="X", side="B" if oid == 1 else "A", oid=oid,
                         px=str(oid + 9), raw_book_diff=change)
            print(json.dumps(dict(row, events=[event])), file=d)
            print(json.dumps(dict(row, events=[])), file=f)
    r = hg.NodeReplay(diffs, fills, checkpoints, "X", 2, heights=[0, 4])
    frame = r.top_of_book()
    assert kit._mids(r) == [None, 10.5, 10.5, 10.5]
    assert kit._mids(r, 7.0) == [7.0, 10.5, 10.5, 10.5]
    r.blocks = lambda depth: iter([frame.head(1)])
    assert backtest._marks(r, 7.0) == (frame.head(1)["ts_ns"].to_list(), [7.0])
