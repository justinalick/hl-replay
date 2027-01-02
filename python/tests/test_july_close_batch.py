"""A failed gzip flush must not keep other coins' staging files open."""

import pytest
from test_july_missing_coin import START, server  # noqa: F401

from hyperghost import _july2026, data


def test_first_trade_flush_failure_closes_both_writers(tmp_path, server, monkeypatch):  # noqa: F811
    opened, flushed = [], []
    original = data._GzipOut

    class Writer(original):
        def __init__(self, path, level):
            super().__init__(path, level)
            if "trades" in path.name:
                opened.append(self)

        def close(self):
            super().close()
            if self in opened:
                flushed.append(self)
                if len(flushed) == 1:
                    raise OSError("disk full")

    monkeypatch.setattr(data, "_GzipOut", Writer)
    dest = tmp_path / "out"
    with pytest.raises(data.FetchError, match="disk full"):
        _july2026.fetch_window(["BTC", "ETH"], data._parse_start(START), 60, dest, server.base, 5, 1, None)
    assert len(opened) == 2
    assert all(w.fh.closed and w.gz.closed for w in opened)
    assert not list(dest.iterdir())
