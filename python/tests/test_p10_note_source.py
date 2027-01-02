"""Negative cache entries apply only to the requested mirror and hour."""

import json
from pathlib import Path

import pytest

from hyperghost import _july2026, data


@pytest.mark.parametrize("field", ["base_url", "coin", "hour", "schema", "written_by", "legacy", "broken"])
def test_missing_note_identity(tmp_path, monkeypatch, field):
    calls = []

    def download(coins, t, minutes, dest, base, *args, faults=None):
        calls.append(base)
        if len(calls) == 1:
            raise data.DatasetError("lost blocks")
        (Path(dest) / _july2026._names("BTC", t, 3600)[0]).mkdir()

    def fetch(base):
        return data.fetch_july_2026_hours("BTC", "2026-07-19T00:00Z", 1, dest=tmp_path, base_url=base)

    monkeypatch.setattr(_july2026, "fetch_window", download)
    base = "https://archive.invalid/a"
    missing = fetch(base)
    assert missing["left_out"] and fetch(base + "/")["left_out"] == missing["left_out"]
    assert calls == [base]
    path, = tmp_path.iterdir()
    m = json.loads(path.read_text())
    if field == "base_url":
        base = "https://archive.invalid/b"
    elif field == "legacy":
        m.pop("base_url", None)
    else:
        m[field] = "wrong"
    path.write_text("{" if field == "broken" else json.dumps(m))
    assert fetch(base)["left_out"] == []
    assert len(calls) == 2
