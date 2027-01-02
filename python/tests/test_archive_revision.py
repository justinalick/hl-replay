"""A partial fetch can leave replayable older bytes under a newer manifest."""
import hashlib
import json
from pathlib import Path

import pytest

import hyperghost
from hyperghost import data, kit


def test_sweep_does_not_credit_stale_intervals_to_new_manifest(tmp_path):
    day = "2026-12-16"
    source = tmp_path / f"sol-{day}"
    source.mkdir()
    cache = tmp_path / "cache"
    fixture = hyperghost.node_fixture_paths()
    lo, mid, hi = 1260150000, 1260160000, 1260170000
    files = []

    def add(stream, point, raw, **bounds):
        name = f"{stream}-{point}.gz"
        (source / name).write_bytes(raw)
        files.append(dict(stream=stream, path=name, bytes=len(raw), sha256=hashlib.sha256(raw).hexdigest(), **bounds))

    for stream in ("diffs", "fills"):
        add(stream, mid, Path(fixture[stream]).read_bytes(), **{"from": lo + 1, "to": mid})
        add(stream, hi, b"unselected", **{"from": mid + 1, "to": hi})
    for h, path in zip((lo, mid), fixture["checkpoints"]):
        add("checkpoint", h, Path(path).read_bytes(), height=h)
    add("checkpoint", hi, b"unselected", height=hi)
    manifest = dict(format="hyperghost-dataset", version=1, market="SOL", day=day, from_block=lo + 1,
                    to_block=hi, sz_decimals=2, files=files)
    (source / "manifest.json").write_text(json.dumps(manifest))
    data.fetch_node("SOL", day, cache, base_url=tmp_path, blocks=(mid, mid))

    # Change gzip mtime only. Both revisions verify against the same books.
    diff = source / files[0]["path"]
    raw = bytearray(diff.read_bytes())
    assert raw[:2] == b"\x1f\x8b"
    raw[4] ^= 1
    diff.write_bytes(raw)
    files[0]["sha256"] = hashlib.sha256(raw).hexdigest()
    (source / "manifest.json").write_text(json.dumps(manifest))
    data.fetch_node("SOL", day, cache, base_url=tmp_path, blocks=(hi, hi))

    config = {"strategy": "join_touch", "grid": {"size": [0.3]},
              "train": [{"archive": str(cache / source.name), "blocks": [mid, mid]}],
              "test": [{"fixture": "xyz:GOLD"}]}
    with pytest.raises(ValueError, match="SHA-256.*diffs"):
        kit.sweep(config, workers=1)

    data.fetch_node("SOL", day, cache, base_url=tmp_path, blocks=(mid, mid))
    (cache / source.name / files[1]["path"]).unlink()  # Outside requested blocks.
    assert kit.sweep(config, workers=1)["windows"][0]["files_sha256"]
