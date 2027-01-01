"""Maker legs omit their price and inherit the order's exchange tick."""

import json

import hyperghost as hg
import pytest
from hyperghost.shadow import parity


@pytest.mark.parametrize("schema", [1, 2])
def test_maker_fill_uses_the_accepted_tick(tmp_path, schema):
    replay = hg.NodeReplay(**hg.node_fixture_paths("SOL"))
    intent = dict(coin="SOL", side="bid", px=53.87199999999999, sz=1, latency=1, tif="alo")
    rows = []
    for i, height in enumerate([1_260_150_001, 1_260_150_089]):
        rows.append(dict(
            schema=schema, intent=intent, valid=True, sequence=i, offsets=[0, 0],
            head=[height, 0], depth=1, book=replay.l2_at(depth=1, block=height).rows(),
            outcome=dict(state="filled" if i else "pending", taker_fills=[],
                         fills=[[height, 1]] if i else []),
        ))
    path = tmp_path / "maker.jsonl"

    def check():
        path.write_text("".join(json.dumps(r) + "\n" for r in rows))
        return parity(replay, path)

    assert check()["state"] == "books_and_fills_match"
    intent["px"] = 53.872
    assert check()["state"] == "books_and_fills_match"
    rows[-1]["outcome"]["fills"][0][1] = 0.99
    assert check()["state"] == "fill_divergence"
