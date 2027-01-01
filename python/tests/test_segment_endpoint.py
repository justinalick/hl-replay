import json


import hyperghost as hg


def window(root, height, decimals=2):
    checkpoint = root / "empty.json"
    checkpoint.write_text(json.dumps([["X", [[], []]]]))
    stream = root / f"block-{height}"
    stream.write_text(json.dumps(dict(block_number=height, local_time="x", events=[],
                                      block_time=f"2026-01-01T00:00:0{height}.0")) + "\n")
    return hg.NodeReplay(stream, stream, [checkpoint, checkpoint], "X", decimals,
                         heights=[height - 1, height])


def test_verified_to_is_a_height_not_a_count(tmp_path):
    windows = [window(tmp_path, i) for i in (1, 2, 3)]
    v = hg.simulate_segments(windows, hg.Strategy()).assumptions["verification"]
    assert v["input_counts"]["blocks"] == 3
    assert v["input_counts"]["checkpoints_checked"] == 3
    assert v["input_counts"]["verified_to"] == v["verified_to"] == 3
