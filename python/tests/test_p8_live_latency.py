"""A flag must not enqueue a virtual order with an implicit block delay."""

import gzip
import shutil

import pytest

import hyperghost as hg


def test_virtual_order_delay_rejects_flags_before_submission(tmp_path):
    paths = hg.node_fixture_paths("SOL")
    ck = tmp_path / "ck"
    ck.mkdir()
    shutil.copy(paths["checkpoints"][0], ck)
    for key, kind in (("diffs", "raw_book_diffs"), ("fills", "fills")):
        folder = tmp_path / f"node_{kind}_by_block" / "hourly" / "20260206"
        folder.mkdir(parents=True)
        with gzip.open(paths[key], "rb") as src:
            (folder / "16").write_bytes(next(src))
    reader = hg.Live(tmp_path, ck, {"SOL": 2}, watch=False)
    for _ in reader.updates(seconds=5):
        if reader.health()["serving"]:
            break
    assert reader.health()["serving"]
    for flag in (True, False):
        with pytest.raises(TypeError, match="latency"):
            reader.place("SOL", "bid", 53.872, 1, latency=flag)
    assert reader.place("SOL", "bid", 53.872, 1, latency=1) == 0
