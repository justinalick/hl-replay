"""The manifest, not a filename heuristic, supplies verified block heights."""

import hashlib
import json

import hyperghost as hg
from hyperghost import data, kit


def test_renamed_checkpoints_replay_across_resumed_intervals(tmp_path):
    day = "2026-12-16"
    folder = tmp_path / f"sol-{day}"
    folder.mkdir()
    files = []

    def add(name, value, stream, **meta):
        raw = (json.dumps(value) + "\n").encode()
        (folder / name).write_bytes(raw)
        files.append(dict(path=name, stream=stream, bytes=len(raw),
                          sha256=hashlib.sha256(raw).hexdigest(), **meta))

    for n in range(3):
        add(f"book-{n}.json", [["SOL", [[], []]]], "checkpoint", height=n)
        if n:
            for stream in ("diffs", "fills"):
                row = dict(block_number=n, block_time=f"2026-12-16T00:00:0{n}.0",
                           local_time="x", events=[])
                add(f"{stream}-{n}.jsonl", row, stream, **{"from": n, "to": n})
    manifest = dict(format="hyperghost-dataset", version=1, market="SOL", day=day,
                    from_block=1, to_block=2, sz_decimals=2, files=files[::-1])
    (folder / "manifest.json").write_text(json.dumps(manifest))
    cache = tmp_path / "cache"
    part = data.fetch_node("SOL", day, cache, blocks=(2, 2), base_url=tmp_path)
    assert hg.NodeReplay(**part)._session.node_bounds == (1, 2)
    (folder / "book-1.json").unlink()
    full = data.fetch_node("SOL", day, cache, base_url=tmp_path)
    assert hg.NodeReplay(**full)._session.node_bounds == (0, 2)
    _, reopened = kit._archive_paths(cache / folder.name)
    for paths in (full, reopened):
        assert [s._session.node_bounds for s in data.node_segments(paths)] == [(0, 1), (1, 2)]
