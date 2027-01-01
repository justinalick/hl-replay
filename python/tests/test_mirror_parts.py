"""Interleave two attempts to fetch the same Oxford member."""

import importlib.util
from pathlib import Path

import pytest


@pytest.mark.parametrize("interrupt", [True, False])
def test_overlapping_fetches(tmp_path, monkeypatch, interrupt):
    path = Path(__file__).resolve().parents[2] / "scripts" / "mirror_oxford.py"
    spec = importlib.util.spec_from_file_location("mirror_oxford", path)
    mirror = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mirror)
    target = tmp_path / "ex0.gz"
    source = b"abcdefg"
    ranges = [(target, 0, len(source))]
    monkeypatch.setattr(mirror, "PIECE", 3)
    monkeypatch.setattr(mirror, "get_range", lambda name, start, end: source[start:end + 1])

    class Second:
        def map(self, write, jobs):
            if interrupt:
                raise OSError("stopped after preallocation")
            return map(write, jobs)

    class First:
        def map(self, write, jobs):
            yield from map(write, jobs)
            # The first attempt has written every piece but has yet to rename.
            if interrupt:
                with pytest.raises(OSError, match="preallocation"):
                    mirror.fetch("diffs", ranges, Second())
            else:
                mirror.fetch("diffs", ranges, Second())
                assert target.read_bytes() == source

    mirror.fetch("diffs", ranges, First())
    assert target.read_bytes() == source
    assert list(tmp_path.iterdir()) == [target]
