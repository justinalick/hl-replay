"""M28: hl_replay.extract writes an archive that replays like the raw files."""

import json
from pathlib import Path

import pytest

import hl_replay


def test_extract_roundtrip(tmp_path):
    out = tmp_path / "sol"
    m = hl_replay.extract(Path(hl_replay.__file__).parent / "fixture" / "node", out, ["SOL"])
    assert m["format"] == "hl-replay-archive" and m["version"] == 1
    assert (m["from_block"], m["to_block"]) == (1260150001, 1260160000)
    (v,) = m["verified"]
    assert v["coin"] == "SOL" and v["checkpoints_matched"] == 1

    raw = hl_replay.NodeReplay(**hl_replay.node_fixture_paths())
    arc = hl_replay.NodeReplay.from_archive(out, "SOL")
    assert arc.report == raw.report
    assert arc.events().equals(raw.events())
    (seg,) = list(hl_replay.NodeReplay.segments_from_archive(out, "SOL"))
    assert seg.report == raw.report

    # hl-replay check reads the archive like node output.
    assert hl_replay.check(out)["problems"] == 0


def test_extract_refuses(tmp_path):
    node = Path(hl_replay.__file__).parent / "fixture" / "node"
    with pytest.raises(ValueError, match="szDecimals"):
        hl_replay.extract(node, tmp_path / "a", ["ZZZ"])
    with pytest.raises(RuntimeError, match="no ZZZ book"):
        hl_replay.extract(node, tmp_path / "b", ["ZZZ"], verify=False)
    out = tmp_path / "c"
    hl_replay.extract(node, out, ["SOL"])
    with pytest.raises(ValueError, match="not in this archive"):
        hl_replay.NodeReplay.from_archive(out, "BTC")
    man = out / "hl-replay-archive.json"
    m = json.loads(man.read_text())
    m["version"] = 99
    man.write_text(json.dumps(m))
    with pytest.raises(RuntimeError, match="version 99"):
        hl_replay.NodeReplay.from_archive(out, "SOL")


def test_extract_with_parquet_checkpoints(tmp_path):
    """Checkpoints as flat tables (Hydromancer's l4_snapshots layout)."""
    import gzip

    import polars as pl

    f = hl_replay.node_fixture_paths()
    cks = tmp_path / "l4_snapshots"
    cks.mkdir()
    for path in f["checkpoints"]:
        h = int(Path(path).name.split("_")[1])
        ((coin, (bids, asks)),) = json.loads(gzip.open(path).read())
        rows = [
            {"block_number": h, "coin": coin, "side": o["side"], "oid": o["oid"],
             "px": o["limitPx"], "sz": o["sz"]}
            for o in bids + asks
        ]
        pl.DataFrame(rows).write_parquet(cks / f"{h}.parquet")
    out = tmp_path / "arc"
    m = hl_replay.extract(None, out, ["SOL"], checkpoints=cks, diffs=[f["diffs"]], fills=[f["fills"]])
    assert m["verified"][0]["checkpoints_matched"] == 1
    raw = hl_replay.NodeReplay(**f)
    assert hl_replay.NodeReplay.from_archive(out, "SOL").report == raw.report
