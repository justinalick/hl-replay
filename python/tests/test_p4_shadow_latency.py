"""Live places a zero-latency order at the earliest next chain block."""

import json

import hyperghost as hg
import pytest
from hyperghost.shadow import parity


@pytest.mark.parametrize("latency", [0, 1])
@pytest.mark.parametrize("start", [1_260_150_001, 1_260_150_005])
def test_next_chain_block(tmp_path, start, latency):
    replay = hg.NodeReplay(**hg.node_fixture_paths("SOL"))
    path = tmp_path / "probe"
    intent = dict(coin="SOL", side="bid", px=54, sz=1, tif="ioc", latency=latency)
    for i in range(2):
        height = start + i
        row = dict(
            schema=2, valid=True, sequence=i, offsets=[0, 0], intent=intent,
            head=[height, 0], depth=1, book=replay.l2_at(depth=1, block=height).rows(),
            outcome=dict(state="filled" if i else "pending", fills=[],
                         taker_fills=[[height, 53.873, 1]] if i else []),
        )
        with path.open("a") as f:
            f.write(json.dumps(row) + "\n")
        report = parity(replay, path)
        assert report["chain_arrival"] == start + 1
        quiet = start == 1_260_150_005
        assert report["active_arrival"] == start + (2 if quiet else 1)
        expected = "inactive_arrival" if quiet else "books_and_fills_match"
        assert report["state"] == (expected if i else "pending")
