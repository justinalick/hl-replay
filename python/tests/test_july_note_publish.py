"""Overlapping July downloads can both discover the same missing hour."""

import json
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Barrier

import pytest

from hyperghost import _july2026, data


START = "2026-07-19T00:00Z"


def missing(*args, **kwargs):
    raise data.DatasetError("lost blocks")


def fetch(dest):
    return data.fetch_july_2026_hours("BTC", START, 1, dest=dest)


def test_concurrent_missing_notes_have_separate_staging(tmp_path, monkeypatch):
    monkeypatch.setattr(_july2026, "fetch_window", missing)
    both_staged = Barrier(2)
    write = Path.write_text

    def pause_after_write(path, *args, **kwargs):
        n = write(path, *args, **kwargs)
        both_staged.wait(timeout=10)
        return n

    monkeypatch.setattr(Path, "write_text", pause_after_write)
    with ThreadPoolExecutor(max_workers=2) as pool:
        a, b = list(pool.map(fetch, [tmp_path, tmp_path]))
    assert a == b
    assert a["left_out"] == [{"hour": START, "coin": "BTC", "reason": "lost blocks"}]
    note, = tmp_path.iterdir()
    assert json.loads(note.read_text())["reason"] == "lost blocks"
    assert fetch(tmp_path)["fetched"] == 0


def test_interrupted_note_leaves_no_partial_file(tmp_path, monkeypatch):
    monkeypatch.setattr(_july2026, "fetch_window", missing)
    write = Path.write_text

    def fail(path, text, **kwargs):
        write(path, text[:4], **kwargs)
        raise OSError("disk full")

    monkeypatch.setattr(Path, "write_text", fail)
    with pytest.raises(OSError, match="disk full"):
        fetch(tmp_path)
    assert not list(tmp_path.iterdir())


@pytest.mark.parametrize("winner", ["identical", "different", "longer", "missing"])
def test_denied_replace_requires_identical_published_note(tmp_path, monkeypatch, winner):
    monkeypatch.setattr(_july2026, "fetch_window", missing)
    denied = PermissionError("concurrent replacement denied")

    def lose_race(src, dst):
        if winner == "identical":
            dst.write_bytes(src.read_bytes())
        elif winner == "longer":
            dst.write_bytes(src.read_bytes() + b"x")
        elif winner == "different":
            dst.write_bytes(b'{"reason":"other"}')
        raise denied

    monkeypatch.setattr(_july2026.os, "replace", lose_race)
    if winner == "identical":
        result = fetch(tmp_path)
        assert result["left_out"] == [{"hour": START, "coin": "BTC", "reason": "lost blocks"}]
        assert fetch(tmp_path)["fetched"] == 0
    else:
        with pytest.raises(PermissionError) as error:
            fetch(tmp_path)
        assert error.value is denied
    assert not list(tmp_path.glob(".missing.*"))
    if winner == "different":
        note, = tmp_path.iterdir()
        assert note.read_bytes() == b'{"reason":"other"}'
