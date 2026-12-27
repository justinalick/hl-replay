"""M28: hyperghost.extract writes an archive that replays like the raw files."""

import json
from pathlib import Path

import pytest

import hyperghost


def test_extract_roundtrip(tmp_path):
    out = tmp_path / "sol"
    m = hyperghost.extract(Path(hyperghost.__file__).parent / "fixture" / "node", out, ["SOL"])
    assert m["format"] == "hyperghost-archive" and m["version"] == 1
    assert (m["from_block"], m["to_block"]) == (1260150001, 1260160000)
    (v,) = m["verified"]
    assert v["coin"] == "SOL" and v["checkpoints_matched"] == 1

    raw = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
    arc = hyperghost.NodeReplay.from_archive(out, "SOL")
    assert arc.report == raw.report
    assert arc.events().equals(raw.events())
    (seg,) = list(hyperghost.NodeReplay.segments_from_archive(out, "SOL"))
    assert seg.report == raw.report

    # hyperghost check reads the archive like node output.
    assert hyperghost.check(out)["problems"] == 0


def test_extract_refuses(tmp_path):
    node = Path(hyperghost.__file__).parent / "fixture" / "node"
    with pytest.raises(ValueError, match="szDecimals"):
        hyperghost.extract(node, tmp_path / "a", ["ZZZ"])
    with pytest.raises(RuntimeError, match="no ZZZ book"):
        hyperghost.extract(node, tmp_path / "b", ["ZZZ"], verify=False)
    out = tmp_path / "c"
    hyperghost.extract(node, out, ["SOL"])
    with pytest.raises(ValueError, match="not in this archive"):
        hyperghost.NodeReplay.from_archive(out, "BTC")
    man = out / "hyperghost-archive.json"
    m = json.loads(man.read_text())
    m["version"] = 99
    man.write_text(json.dumps(m))
    with pytest.raises(RuntimeError, match="version 99"):
        hyperghost.NodeReplay.from_archive(out, "SOL")


def test_extract_with_parquet_checkpoints(tmp_path):
    """Checkpoints as flat tables (Hydromancer's l4_snapshots layout)."""
    import gzip

    import polars as pl

    f = hyperghost.node_fixture_paths()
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
    m = hyperghost.extract(None, out, ["SOL"], checkpoints=cks, diffs=[f["diffs"]], fills=[f["fills"]])
    assert m["verified"][0]["checkpoints_matched"] == 1
    raw = hyperghost.NodeReplay(**f)
    assert hyperghost.NodeReplay.from_archive(out, "SOL").report == raw.report
