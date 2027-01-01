"""Archive manifests can list complete checkpoint intervals in any order."""

import json

import pytest

from hyperghost import backtest


@pytest.mark.parametrize("reverse", [False, True])
@pytest.mark.parametrize("first, last", [(0, 4), (1, 3)])
def test_split_uses_block_order_and_only_intervals_on_disk(tmp_path, reverse, first, last):
    files = []
    for i in range(4):
        for stream in ("diffs", "fills"):
            name = f"{stream}_{i}.gz"
            files.append({"stream": stream, "path": name, "from": 100 * i + 1, "to": 100 * i + 100})
            if first <= i < last:
                (tmp_path / name).touch()
    for i in range(5):
        name = f"ck_{i}.gz"
        files.append({"stream": "checkpoint", "path": name, "height": 100 * i})
        if first <= i <= last:
            (tmp_path / name).touch()
    if reverse:
        files.reverse()
    (tmp_path / "manifest.json").write_text(json.dumps(
        {"market": "SOL", "sz_decimals": 2, "from_block": 1, "to_block": 400, "files": files}))

    steps = backtest.split_archive(tmp_path, 2)
    assert [w["blocks"] for w in steps] == [[first * 100 + 1, 200], [201, last * 100]]
    assert [w["label"] for w in steps] == [f"SOL {first * 100 + 1}..200", f"SOL 201..{last * 100}"]
