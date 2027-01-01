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


@pytest.mark.parametrize("count", [1, 2])
def test_no_runs_is_a_value_error(tmp_path, count):
    windows = [window(tmp_path, i + 1) for i in range(count)]
    with pytest.raises(ValueError, match="run"):
        hg._segments(windows, [])
    assert len(hg._segments(windows, [(hg.Strategy(), 1)])) == 1
