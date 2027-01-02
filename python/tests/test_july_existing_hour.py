"""Resumption and replay must agree when old missing notes survive a repair."""

from pathlib import Path

import pytest
from test_july_missing_coin import START, server  # noqa: F401

from hyperghost import _july2026, data


def test_fetched_hour_supersedes_missing_note(tmp_path, server):  # noqa: F811
    dest = tmp_path / "data"
    dest.mkdir()
    t = data._parse_start(START)
    _july2026._note(dest, "BTC", t).write_text('{"reason":"lost blocks"}')
    paths = data.fetch_july_2026("BTC", START, dest=dest, base_url=server.base)
    requests = len(server.requests)

    def resume():
        return data.fetch_july_2026_hours("BTC", START, 1, dest=dest, base_url=server.base)

    assert _july2026.local_hours("BTC", START, 1, dest)[0]["paths"] == paths
    assert resume() == {"coins": ["BTC"], "hours": 1, "fetched": 0, "left_out": []}
    Path(paths[0]).write_bytes(b"partial")
    with pytest.raises(data.FetchError, match="SHA-256"):
        resume()
    assert len(server.requests) == requests
