import json

import pytest

import hyperghost as hg


def window(root, height, decimals=2):
    checkpoint = root / "empty.json"
    checkpoint.write_text(json.dumps([["X", [[], []]]]))
    stream = root / f"block-{height}"
    stream.write_text(json.dumps(dict(block_number=height, local_time="x", events=[],
                                      block_time=f"2026-01-01T00:00:0{height}.0")) + "\n")
    return hg.NodeReplay(stream, stream, [checkpoint, checkpoint], "X", decimals,
                         heights=[height - 1, height])


def test_empty_seam_cannot_change_order_units(tmp_path):
    class Bid(hg.Strategy):
        def on_start(self, ctx):
            ctx.submit("bid", 10, 2)

    def run(decimals):
        return hg.simulate_segments([window(tmp_path, 1), window(tmp_path, 2, decimals)], Bid())

    good = run(2)
    assert good.orders["px"].to_list() == [10.0]
    assert good.orders["sz"].to_list() == [2.0]
    with pytest.raises(ValueError, match="decimal"):
        run(3)
