"""Interrupt a July index build at every byte of each progress file."""

import lzma
import struct
import tarfile
from datetime import datetime, timezone
from pathlib import Path

import pytest


@pytest.fixture
def script(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts"))
    import index_july_2026
    return index_july_2026


def test_resume_header_walk(tmp_path, monkeypatch, script):
    name = "example"
    path = tmp_path / f"{name}.tsv"
    raw = bytearray()
    for size in (512, 1523):
        entry = tarfile.TarInfo(f"./20260701/{size}.xz")
        entry.size = size
        raw += entry.tobuf() + bytes(size + (-size % 512))
    raw += bytes(512)
    reads = []

    def get(key, bounds):
        first, last = bounds
        reads.append(first)
        assert first in (0, 1024, 3072)
        return bytes(raw[first:last + 1])

    monkeypatch.setattr(script, "get", get)
    script.walk(name, tmp_path)
    full = path.read_bytes()
    for i in range(len(full) + 1):
        path.write_bytes(full[:i])
        reads.clear()
        script.walk(name, tmp_path)
        assert path.read_bytes() == full
        assert reads == [0, 1024, 3072][full[:i].count(b"\n"):]


def test_resume_first_block(tmp_path, monkeypatch, script):
    day = "20260701"
    path = tmp_path / "starts.tsv"
    start = int(datetime(2026, 7, 1, tzinfo=timezone.utc).timestamp())
    raw = lzma.compress(struct.pack("<Q", (start + 12) * 10**9 + 300_000_000))
    reads = []
    monkeypatch.setattr(script, "locate", lambda name, t, idx: None if t.hour else (0, len(raw)))
    monkeypatch.setattr(script, "get", lambda name, bounds: reads.append(bounds) or raw)
    complete = b"2026070100\t12.3\n"
    for i in range(len(complete) + 1):
        path.write_bytes(complete[:i])
        reads.clear()
        assert script.first_blocks(tmp_path, {}, [day])[day] == [12.3] + [None] * 23
        assert path.read_bytes() == complete
        assert len(reads) == int(i < len(complete))
