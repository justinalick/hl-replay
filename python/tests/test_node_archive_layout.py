"""A file checksum cannot verify the interval layout of a resumed archive."""

import hashlib
import json
from pathlib import Path

import pytest

from hyperghost import data

DAY = "2026-12-16"
NAME = f"sol-{DAY}"


@pytest.fixture
def archive(tmp_path):
    folder = tmp_path / NAME
    folder.mkdir()
    files = []

    def add(stream, end_block, **meta):
        name = f"{stream}-{end_block}.gz"
        raw = name.encode()
        (folder / name).write_bytes(raw)
        files.append(dict(stream=stream, path=name, bytes=len(raw), sha256=hashlib.sha256(raw).hexdigest(), **meta))

    for end in (10000, 20000, 30000):
        for stream in ("diffs", "fills", "statuses"):
            add(stream, end, **{"from": end - 9999, "to": end})
    for h in (0, 10000, 20000, 30000):
        add("checkpoint", h, **{"height": h})
    return files


def fetch(root, files, blocks=None):
    m = dict(format="hyperghost-dataset", version=1, market="SOL", day=DAY,
             from_block=1, to_block=30000, sz_decimals=2, files=files)
    (root / NAME / "manifest.json").write_text(json.dumps(m))
    return data.fetch_node("SOL", DAY, root / "cache", base_url=root, blocks=blocks)


def test_resumed_segments_follow_block_order(tmp_path, archive):
    initial = fetch(tmp_path, archive, (10000, 10001))
    victim = Path(initial["fills"][0])
    victim.write_bytes(b"corrupt")
    keep = Path(initial["diffs"][0])
    mtime = keep.stat().st_mtime_ns
    # The cached member must be reused even when its source is now unavailable.
    (tmp_path / NAME / keep.name).unlink()
    replay = fetch(tmp_path, archive[::-1], (10000, 10001))
    assert replay == initial
    assert victim.read_bytes() == victim.name.encode()
    assert keep.stat().st_mtime_ns == mtime
    assert len(replay["diffs"]) == 2
    assert [Path(p).name for p in replay["checkpoints"]] == [f"checkpoint-{n}.gz" for n in (0, 10000, 20000)]


@pytest.mark.parametrize("fault", ["missing interval", "partial statuses", "misaligned", "checkpoint",
                                   "duplicate", "file reuse", "manifest overwrite", "gap", "overlap"])
def test_incomplete_or_ambiguous_archive(tmp_path, archive, fault):
    if fault == "missing interval":
        del archive[3:6]
    elif fault == "partial statuses":
        del archive[5]
    elif fault == "misaligned":
        archive[4]["from"] += 1
    elif fault == "checkpoint":
        del archive[-2]
    elif fault == "duplicate":
        archive.append(archive[1])
    elif fault in ("file reuse", "manifest overwrite"):
        archive[3]["path"] = archive[0]["path"] if fault == "file reuse" else "manifest.json"
        if fault == "file reuse":
            archive[3].update({k: archive[0][k] for k in ("bytes", "sha256")})
    else:
        for f in archive[3:6]:
            f["from"] += 1 if fault == "gap" else -1
    with pytest.raises(data.FetchError, match="manifest.json"):
        fetch(tmp_path, archive, (10001, 20000) if fault == "missing interval" else None)
    assert not (tmp_path / "cache").exists()


def test_optional_statuses_and_single_block(tmp_path, archive):
    result = fetch(tmp_path, [f for f in archive if f["stream"] != "statuses"], (10001, 10001))
    assert result["statuses"] is None
    assert [Path(p).name for p in result["fills"]] == ["fills-20000.gz"]
    assert len(result["checkpoints"]) == 2
