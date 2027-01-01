"""Simulate Windows newline translation even on Unix."""

from pathlib import Path

import pytest


@pytest.mark.parametrize("ending", [b"\n", b"\r\n"])
def test_resume_writes_a_portable_line_terminator(tmp_path, monkeypatch, ending):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts"))
    import index_july_2026 as script

    original = Path.open

    def windows(self, mode="r", *args, **kwargs):
        if mode == "a":
            kwargs.setdefault("newline", "\r\n")
        return original(self, mode, *args, **kwargs)

    monkeypatch.setattr(Path, "open", windows)
    monkeypatch.setattr(script, "get", lambda name, bounds: bytes(512))
    path = tmp_path / "example.tsv"
    row = b"first\t0\t512" + ending
    path.write_bytes(row + b"end\t1024\t0\r")
    script.walk("example", tmp_path)
    assert path.read_bytes() == row + b"end\t1024\t0\n"
