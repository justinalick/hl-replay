"""Invalid capture settings must not leave a live probe competing with the retry."""

import gzip
import shutil
from decimal import Decimal
from itertools import islice

import hyperghost as hg
import pytest
from hyperghost.shadow import Journal


@pytest.mark.parametrize("change", [
    {"px": Decimal("53.872")},
    {"depth": 1.5},
    {"depth": True},
    {"depth": 1 << 80},
])
def test_failed_capture_does_not_take_the_retry_fill(tmp_path, change):
    paths = hg.node_fixture_paths("SOL")
    ck = tmp_path / "ck"
    ck.mkdir()
    shutil.copy(paths["checkpoints"][0], ck)
    updates = {}
    for key, kind in (("diffs", "raw_book_diffs"), ("fills", "fills")):
        folder = tmp_path / f"node_{kind}_by_block" / "hourly" / "20260206"
        folder.mkdir(parents=True)
        with gzip.open(paths[key], "rb") as src:
            (folder / "16").write_bytes(next(src))
            updates[folder / "16"] = b"".join(islice(src, 88))

    reader = hg.Live(tmp_path, ck, {"SOL": 2}, watch=False)
    for _ in reader.updates(seconds=5):
        if reader.health()["serving"]:
            break
    assert reader.head()[0] == 1_260_150_001
    path = tmp_path / "probe"
    options = dict(coin="SOL", side="bid", px=53.872, sz=1000)
    with pytest.raises((ValueError, TypeError, OverflowError)):
        Journal(reader, path, **dict(options, **change)).close()

    retry = reader.place("SOL", "bid", 53.872, 1)
    for file, data in updates.items():
        with file.open("ab") as f:
            f.write(data)
    for _ in reader.updates(seconds=5):
        if reader.head()[0] == 1_260_150_089:
            break
    assert reader.virtual_order(retry)["fills"] == [(1_260_150_089, 1)]
    assert not path.exists()
