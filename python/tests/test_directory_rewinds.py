"""A later hour can rewind into a verified node replay window."""

import gzip
import json
import shutil
from pathlib import Path

import hyperghost as h
import pytest


def test_directory_and_explicit_files_check_late_fills(tmp_path):
    paths = h.node_fixture_paths("xyz:GOLD")
    checkpoints = tmp_path / "checkpoints"
    checkpoints.mkdir()
    for path in paths["checkpoints"]:
        shutil.copy(path, checkpoints / Path(path).name)
    for key, stream in (
        ("diffs", "raw_book_diffs"),
        ("fills", "fills"),
        ("statuses", "order_statuses"),
    ):
        day = tmp_path / f"node_{stream}_by_block" / "hourly" / "20261217"
        day.mkdir(parents=True)
        shutil.copy(paths[key], day / "3.gz")

    with gzip.open(paths["fills"], "rb") as source:
        first = source.readline()
    start, end = 1_260_580_001, 1_260_590_000
    later = tmp_path / "node_fills_by_block" / "hourly" / "20261217" / "4.gz"
    paths["fills"] = [paths["fills"], later]

    def write_repeat(copy):
        with gzip.open(later, "wb") as out:
            out.write(first.replace(str(start).encode(), str(end + 1).encode()))
            out.write(copy)

    def from_directory():
        return h.NodeReplay.from_node_dir(
            tmp_path, checkpoints, "xyz:GOLD", 4, from_block=start, to_block=end
        )

    write_repeat(first)
    report = from_directory().report
    assert report["checkpoints_checked"] == 1
    assert report == h.NodeReplay(**paths, to_block=end).report

    conflict = json.loads(first)
    conflict["block_time"] = "2026-12-17T03:43:06.000000000"
    write_repeat((json.dumps(conflict) + "\n").encode())
    message = f"block {start} has two different copies"
    with pytest.raises(RuntimeError, match=message):
        h.NodeReplay(**paths, to_block=end)
    with pytest.raises(RuntimeError, match=message):
        from_directory()
