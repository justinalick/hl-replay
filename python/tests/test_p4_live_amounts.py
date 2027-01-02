"""Live probes must enforce the same amount types as replay submissions."""

import gzip
import shutil

import hyperghost as hg
import pytest


@pytest.mark.parametrize("px, sz", [(True, 20), (54, True), (False, 20), (54, False)])
def test_boolean_probe_cannot_reserve_an_order(tmp_path, px, sz):
    paths = hg.node_fixture_paths("SOL")
    ck = tmp_path / "ck"
    ck.mkdir()
    shutil.copy(paths["checkpoints"][0], ck)
    for key, stream in (("diffs", "raw_book_diffs"), ("fills", "fills")):
        folder = tmp_path / f"node_{stream}_by_block" / "hourly" / "20260206"
        folder.mkdir(parents=True)
        with gzip.open(paths[key], "rb") as src:
            (folder / "16").write_bytes(next(src))
    reader = hg.Live(tmp_path, ck, {"SOL": 2}, watch=False)
    for _ in reader.updates(seconds=5):
        if reader.health()["serving"]:
            break
    assert reader.health()["serving"]
    first = reader.place("SOL", "bid", 54, 1.0, tif="ioc")
    with pytest.raises(TypeError, match="bool"):
        reader.place("SOL", "bid", px, sz, tif="ioc")
    with pytest.raises(OverflowError):
        reader.place("SOL", "bid", 54, 1, latency=-1)
    assert reader.place("SOL", "bid", 54.0, 1, tif="ioc") == first + 1
