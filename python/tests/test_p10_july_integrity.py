"""The July reader must use files from the window recorded by the downloader."""

import json
from pathlib import Path

import pytest
from test_july_missing_coin import START, server  # noqa: F401

from hyperghost import data


@pytest.mark.parametrize("change", ["bytes", "digest", None])
def test_replay_checks_cached_hour(tmp_path, server, change):  # noqa: F811
    dest = tmp_path / "hours"
    paths = data.fetch_july_2026("BTC", START, dest=dest, base_url=server.base)
    manifest = next(dest.glob("*/*manifest.json"))
    m = json.loads(manifest.read_text())
    if change == "bytes":
        path = Path(paths[0])
        raw = bytearray(path.read_bytes())
        raw[4] ^= 1  # gzip timestamp changes, same replayable rows
        path.write_bytes(raw)
    elif change == "digest":
        m["book_diffs"]["sha256"] = "1" * 64
    manifest.write_text(json.dumps(m))

    def run():
        return [len(list(s)) for s in data.july_2026_stretches("BTC", START, 1, dest=dest)]

    if change:
        with pytest.raises(data.FetchError, match="manifest|SHA-256"):
            run()
    else:
        assert run() == [1]


def test_replacement_after_hash(tmp_path, server, monkeypatch):  # noqa: F811
    dest = tmp_path / "hours"
    paths = data.fetch_july_2026("BTC", START, dest=dest, base_url=server.base)
    digest = data._sha256

    def replace(path):
        result = digest(path)
        if Path(path) == Path(paths[-1]):
            first = Path(paths[0])
            raw = bytearray(first.read_bytes())
            raw[4] ^= 1
            other = first.with_suffix(".new")
            other.write_bytes(raw)
            other.replace(first)
        return result

    monkeypatch.setattr(data, "_sha256", replace)
    with pytest.raises(data.FetchError, match="changed"):
        list(data.july_2026_stretches("BTC", START, 1, dest=dest))
