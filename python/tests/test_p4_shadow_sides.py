"""Every side accepted by Live.place can be replayed from a shadow journal."""

import gzip
import json
import shutil

import hyperghost as hg
import pytest
from hyperghost.shadow import Journal, parity


@pytest.mark.parametrize("side", ["buy", "B", "sell", "A", "bid", "ask"])
def test_live_side_round_trip(tmp_path, side):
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
            updates[folder / "16"] = next(src)

    reader = hg.Live(tmp_path, ck, {"SOL": 2}, watch=False)
    for _ in reader.updates(seconds=5):
        if reader.health()["serving"]:
            break
    assert reader.head()[0] == 1_260_150_001
    path = tmp_path / "probe"
    px = 54 if side in ("buy", "B", "bid") else 53
    with Journal(reader, path, coin="SOL", side=side, px=px, sz=1, tif="ioc",
                 delta=side in ("A", "B")) as journal:
        for file, data in updates.items():
            with file.open("ab") as f:
                f.write(data)
        next(reader.updates(seconds=5))
        assert reader.head()[0] == 1_260_150_002
        assert journal.capture()["outcome"]["taker_fills"]

    assert json.loads(path.read_text().splitlines()[0])["intent"]["side"] == side
    replay = hg.NodeReplay(**paths)
    assert parity(replay, path)["state"] == "books_and_fills_match"
