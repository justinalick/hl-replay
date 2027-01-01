"""A match requires the same side of the maker/taker fee schedule."""

import json

import hyperghost as hg
import pytest
from hyperghost.shadow import parity


@pytest.mark.parametrize("schema", [1, 2])
def test_same_amount_and_price_cannot_mask_a_change_of_liquidity(tmp_path, schema):
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))
    intent = dict(coin="xyz:GOLD", side="bid", px=3674.5, sz=0.01, latency=1, tif="gtc")
    rows = []
    for i, height in enumerate([1_260_580_001, 1_260_580_002]):
        rows.append(dict(
            schema=schema, intent=intent, valid=True, sequence=i, offsets=[0, 0],
            head=[height, 0], depth=1, book=replay.l2_at(depth=1, block=height).rows(),
            outcome=dict(state="filled" if i else "pending", fills=[],
                         taker_fills=[[height, 3674.5, 0.01]] if i else []),
        ))
    path = tmp_path / "liquidity.jsonl"

    def check():
        path.write_text("".join(json.dumps(r) + "\n" for r in rows))
        return parity(replay, path)

    assert check()["state"] == "books_and_fills_match"
    rows[-1]["outcome"].update(taker_fills=[], fills=[[1_260_580_002, 0.01]])
    report = check()
    assert report["state"] == "fill_divergence"
    assert report["row"] == 1
    assert report["recorded"] == report["simulated"]
    assert report["simulated_takers"] == 1
    assert report["recorded_takers"] == 0
