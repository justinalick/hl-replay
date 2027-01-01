"""Refuse corrupt tar headers before they enter the resumable July index."""

import tarfile
from pathlib import Path

import pytest


@pytest.mark.parametrize("fault", ["hour", "size", None])
def test_walk_checks_header_before_recording(tmp_path, monkeypatch, fault):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts"))
    import index_july_2026 as script

    entry = tarfile.TarInfo("./20260701/0.jsonl.xz")
    entry.size = 4
    head = entry.tobuf()
    if fault == "hour":
        head = head.replace(b"/0.", b"/1.")
    if fault == "size":
        head = head[:135] + b"0" + head[136:]
    monkeypatch.setattr(script, "get", lambda name, bounds: bytes(512) if bounds[0] else head)
    progress = tmp_path / "archive.tsv"
    if fault is None:
        script.walk("archive", tmp_path)
        assert progress.read_text() == f"{entry.name}\t0\t4\nend\t1024\t0\n"
    else:
        with pytest.raises(SystemExit, match="header"):
            script.walk("archive", tmp_path)
        assert progress.read_bytes() == b""
