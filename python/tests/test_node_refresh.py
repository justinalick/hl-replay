"""An unsuccessful mirror refresh must not damage an already fetched archive."""
import hashlib
import json
import os
from pathlib import Path

import pytest

from hyperghost import data


DAY = "2026-12-16"
NAME = f"sol-{DAY}"


def mirror(root, revision):
    folder = root / NAME
    folder.mkdir(parents=True)
    files = []
    for stream, point in (("diffs", 1), ("fills", 1), ("checkpoint", 0), ("checkpoint", 1)):
        name = f"{stream}-{point}.gz"
        raw = (revision + name).encode()
        (folder / name).write_bytes(raw)
        fields = {"height": point} if stream == "checkpoint" else {"from": point, "to": point}
        files.append(dict(path=name, stream=stream, bytes=len(raw), sha256=hashlib.sha256(raw).hexdigest(), **fields))
    manifest = dict(format="hyperghost-dataset", version=1, market="SOL", day=DAY,
                    from_block=1, to_block=1, sz_decimals=2, files=files)
    (folder / "manifest.json").write_text(json.dumps(manifest))
    return root


def snapshot(folder):
    return {f.name: f.read_bytes() for f in folder.iterdir()}


@pytest.mark.parametrize("fault", ["checksum", "missing", "write", "replace", "last checkpoint", None])
def test_refresh_keeps_previous_revision_on_failure(tmp_path, monkeypatch, fault):
    cache = tmp_path / "cache"
    old = mirror(tmp_path / "old", "A")
    new = mirror(tmp_path / "new", "B")
    paths = data.fetch_node("SOL", DAY, cache, base_url=old)
    before = snapshot(cache / NAME)
    last = new / NAME / "checkpoint-1.gz"
    if fault == "checksum":
        last.write_bytes(b"wrong")
    if fault == "missing":
        last.unlink()
    if fault == "write":
        def fail(*args, **kwargs):
            raise OSError("disk full")
        monkeypatch.setattr(Path, "write_text", fail)
    if fault in ("replace", "last checkpoint"):
        replace = os.replace
        victim = cache / NAME / ("manifest.json" if fault == "replace" else last.name)

        def failed_replace(src, dst):
            if dst == victim:
                raise OSError("publish failed")
            replace(src, dst)

        monkeypatch.setattr(os, "replace", failed_replace)
    if fault:
        with pytest.raises((OSError, data.FetchError)):
            data.fetch_node("SOL", DAY, cache, base_url=new)
        assert snapshot(cache / NAME) == before
    else:
        assert data.fetch_node("SOL", DAY, cache, base_url=new) == paths
        after = snapshot(cache / NAME)
        assert set(after) == set(before)
        for member in json.loads(after["manifest.json"])["files"]:
            assert hashlib.sha256(after[member["path"]]).hexdigest() == member["sha256"]
            assert after[member["path"]].startswith(b"B")


def test_competing_refresh_cannot_mix_revisions(tmp_path, monkeypatch):
    cache = tmp_path / "cache"
    old = mirror(tmp_path / "old", "A")
    first = mirror(tmp_path / "first", "B")
    second = mirror(tmp_path / "second", "C")
    data.fetch_node("SOL", DAY, cache, base_url=old)
    chunks = data._Source.chunks
    winner = None

    def overlap(source, path):
        nonlocal winner
        if path.endswith("checkpoint-1.gz"):
            monkeypatch.setattr(data._Source, "chunks", chunks)
            data.fetch_node("SOL", DAY, cache, base_url=second)
            winner = {f.name: f.read_bytes() for f in (cache / NAME).iterdir() if f.is_file()}
        yield from chunks(source, path)

    monkeypatch.setattr(data._Source, "chunks", overlap)
    with pytest.raises(data.FetchError, match="changed"):
        data.fetch_node("SOL", DAY, cache, base_url=first)
    assert snapshot(cache / NAME) == winner


def test_expanding_same_revision_resumes_after_interruption(tmp_path):
    cache = tmp_path / "cache"
    root = mirror(tmp_path / "mirror", "A")
    path = root / NAME / "manifest.json"
    m = json.loads(path.read_text())
    m["to_block"] = 2
    for original in m["files"][:2] + m["files"][-1:]:
        name = original["path"].replace("1", "2")
        (path.parent / name).write_bytes((path.parent / original["path"]).read_bytes())
        bounds = {"height": 2} if original["stream"] == "checkpoint" else {"from": 2, "to": 2}
        m["files"].append({**original, "path": name, **bounds})
    path.write_text(json.dumps(m))
    data.fetch_node("SOL", DAY, cache, base_url=root, blocks=(1, 1))
    late = path.parent / "checkpoint-2.gz"
    saved = late.read_bytes()
    late.unlink()
    with pytest.raises(data.FetchError):
        data.fetch_node("SOL", DAY, cache, base_url=root)
    late.write_bytes(saved)
    (path.parent / "fills-2.gz").unlink()
    assert len(data.fetch_node("SOL", DAY, cache, base_url=root)["fills"]) == 2


def test_check_skipped_members_even_if_manifest_is_restored(tmp_path, monkeypatch):
    cache = tmp_path / "cache"
    old = mirror(tmp_path / "old", "A")
    new = mirror(tmp_path / "new", "B")
    data.fetch_node("SOL", DAY, cache, base_url=old)
    # Force a download after the cache hit on fills.
    (cache / NAME / "checkpoint-1.gz").unlink()
    chunks = data._Source.chunks

    def overlap(source, path):
        if path.endswith("checkpoint-1.gz"):
            monkeypatch.setattr(data._Source, "chunks", chunks)
            original = (cache / NAME / "manifest.json").read_bytes()
            data.fetch_node("SOL", DAY, cache, base_url=new)
            # Simulate restoring A's manifest without its skipped members,
            # as can happen when only other intervals were refreshed.
            (cache / NAME / "manifest.json").write_bytes(original)
        yield from chunks(source, path)

    monkeypatch.setattr(data._Source, "chunks", overlap)
    with pytest.raises(data.FetchError, match="changed"):
        data.fetch_node("SOL", DAY, cache, base_url=old)
