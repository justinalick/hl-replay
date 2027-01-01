"""Each archive stream must follow checkpoint order when read from disk."""

import json
from pathlib import Path

from hyperghost import kit


def test_reopen_permuted_archive_by_block(tmp_path):
    files = []
    for stream in ("diffs", "fills", "statuses"):
        for start in ([201, 101] if stream != "fills" else [101, 201]):
            name = f"{stream}-{start}"
            (tmp_path / name).touch()
            files.append({"stream": stream, "path": name, "from": start, "to": start + 99})
    for height in (200, 300, 100):
        files.append({"stream": "checkpoint", "path": f"book-{height}", "height": height})
    manifest = {"market": "SOL", "sz_decimals": 2, "from_block": 101, "to_block": 300, "files": files}
    (tmp_path / "manifest.json").write_text(json.dumps(manifest))

    all_blocks, _ = kit._archive_paths(tmp_path)
    assert (all_blocks["from_block"], all_blocks["to_block"]) == (101, 300)
    for start in (101, 201):
        _, paths = kit._archive_paths(tmp_path, [start, start + 1])
        for stream in ("diffs", "fills", "statuses"):
            assert [Path(p).name for p in paths[stream]] == [f"{stream}-{start}"]
        assert [Path(p).name for p in paths["checkpoints"]] == [f"book-{start - 1}", f"book-{start + 99}"]
