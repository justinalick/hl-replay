"""Skipping replay verification must still produce a readable archive layout."""

import json
import shutil
import subprocess

import pytest

from test_build_dataset import bd


@pytest.mark.skipif(not shutil.which("zstd"), reason="needs zstd")
@pytest.mark.parametrize("missing", ["diffs", "fills", "statuses"])
def test_required_streams(tmp_path, monkeypatch, missing):
    monkeypatch.setenv(bd.EXCLUDE_ENV, "")
    monkeypatch.setenv(bd.EXCLUDE_ADDR_ENV, "")
    monkeypatch.setattr(bd, "INTERVAL", 1)
    out = tmp_path / "out"
    book = subprocess.check_output(["zstd", "-cq"], input=b'[["SOL",[[],[]]]]')
    for h in (100000, 100001):
        (tmp_path / f"l4_abci_{h}.json.zst").write_bytes(book)
    row = dict(block_number=100001, block_time="2026-12-16T00:00:01.0", local_time="x", events=[])
    data = subprocess.check_output(["zstd", "-cq"], input=json.dumps(row).encode() + b"\n")
    for stream in {"diffs", "fills", "statuses"} - {missing}:
        (tmp_path / f"{stream}_20261216_1.jsonl.zst").write_bytes(data)
    args = [str(tmp_path), str(out), "--market", "SOL", "--from", "100000", "--to", "100001",
            "--day", "2026-12-16", "--no-verify"]
    if missing == "statuses":
        bd.main(args)
        assert (out / "sol-2026-12-16" / "manifest.json").exists()
    else:
        with pytest.raises(SystemExit, match=missing):
            bd.main(args)
        assert not out.exists()
