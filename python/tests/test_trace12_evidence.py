"""Damaged shadow evidence cannot certify a successful replay."""

import json

import hyperghost as hg
import pytest
from hyperghost.shadow import parity


@pytest.fixture(scope="module")
def source():
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))
    rows = []
    for i, height in enumerate([1_260_580_001, 1_260_580_002]):
        rows.append(dict(
            schema=2, valid=True, sequence=i, offsets=[0, 0],
            intent=dict(coin="xyz:GOLD", side="bid", px=3674.5, sz=0.01, latency=1, tif="gtc"),
            head=[height, 0], depth=1, book=replay.l2_at(depth=1, block=height).rows(),
            outcome=dict(state="filled" if i else "pending", fills=[],
                         taker_fills=[[height, 3674.5, 0.01]] if i else []),
        ))
    return replay, rows


@pytest.mark.parametrize("change", [
    {"valid": "false"}, {"valid": 1}, {"schema": 2.0}, {"sequence": True},
    {"offsets": [False, 0]}, {"depth": 0, "book": []}, {"outcome": None},
    {"head": []}, {"head": [True, 0]},
])
def test_protocol_fields_cannot_be_coerced(tmp_path, source, change):
    replay, rows = source
    path = tmp_path / "damaged.jsonl"
    path.write_text(json.dumps(rows[0]) + "\n" + json.dumps(dict(rows[1], **change)) + "\n")
    assert parity(replay, path) == {"state": "invalid", "row": 1}
