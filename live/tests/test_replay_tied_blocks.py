"""A timestamp and pair of best prices do not identify a node block."""

import json
from types import SimpleNamespace

import pytest

from hg_live.strategy import Frame, Replay, State


@pytest.fixture
def tied(tmp_path):
    hg = pytest.importorskip("hyperghost")
    checkpoints = [tmp_path / name for name in ("start", "end")]
    for path in checkpoints:
        path.write_text(json.dumps([["SOL", [[], []]]]))
    diffs, fills = tmp_path / "diffs", tmp_path / "fills"
    with diffs.open("w") as d, fills.open("w") as f:
        # Two visible quotes and a deeper bid. Block 103 is quiet.
        for height, oid in enumerate([1, 2, None, 3, 3, 1, 2], 101):
            row = dict(block_number=height, block_time="2026-01-01T00:00:01.0", local_time="x")
            events = []
            if oid:
                events.append(dict(
                    user="u", coin="SOL", side="A" if oid == 2 else "B", oid=oid,
                    px={1: "10", 2: "12", 3: "9"}[oid],
                    raw_book_diff={"new": {"sz": "1"}} if height <= 104 else "remove",
                ))
            print(json.dumps(dict(row, events=events)), file=d)
            print(json.dumps(dict(row, events=[])), file=f)
    return hg.NodeReplay(diffs, fills, checkpoints, "SOL", 2, heights=[100, 107])


@pytest.mark.parametrize("second", [101, 102, 104])
def test_tied_frames_must_advance(tied, second):
    heights = iter([102, second, 105])
    seen = []

    def observe(ctx):
        f = Frame("SOL", 1, next(heights), ctx.ts_ns, ctx.ts_ns, 1, 100000, 120000, 100)
        return f, State(0, (), ctx.block)

    policy = SimpleNamespace(decide=lambda f, s: seen.append(f.height) or ())
    replay = Replay(policy, observe, 2)
    if second <= 102:
        with pytest.raises(ValueError, match="replay frame"):
            tied.simulate(replay, latency=1)
        assert seen == [102]
    else:
        tied.simulate(replay, latency=1)
        assert seen == [102, 104, 105]
        # A fresh simulation may revisit the same heights.
        heights = iter(seen.copy())
        tied.simulate(replay, latency=1)
        assert len(replay.trace) == 3
