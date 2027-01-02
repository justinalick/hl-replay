"""The July reader must use files from the window recorded by the downloader."""

import json

import pytest
from test_july_missing_coin import START, server  # noqa: F401

from hyperghost import data


@pytest.mark.parametrize("change", ["coin", "date", "hour", "window_seconds", "file", "first_block",
                                    "last_block", "schema", "written_by", None])
def test_replay_checks_cached_hour(tmp_path, server, change):  # noqa: F811
    dest = tmp_path / "hours"
    paths = data.fetch_july_2026("BTC", START, dest=dest, base_url=server.base)
    manifest = next(dest.glob("*/*manifest.json"))
    m = json.loads(manifest.read_text())
    if change == "file":
        m["trades"]["file"] = "previous.gz"
    elif change:
        m[change] = -1
    manifest.write_text(json.dumps(m))

    def run():
        return [len(list(s)) for s in data.july_2026_stretches("BTC", START, 1, dest=dest)]

    if change:
        with pytest.raises(data.FetchError, match="manifest|SHA-256"):
            run()
    else:
        assert run() == [1]
