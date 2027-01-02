"""A short fetch checks one confirmation row however the XZ reader chunks it."""

import gzip
import io
import lzma
from pathlib import Path

import pytest
from test_data import tar_bytes

from hyperghost import _july2026, data


@pytest.mark.parametrize("split", [1, 2, 3, 4, 5])
@pytest.mark.parametrize("restart", [False, True, "missing", "later"])
def test_short_window_restart(tmp_path, monkeypatch, split, restart):
    start = "2026-07-19T00:00Z"
    t = data._parse_start(start)
    day = f"{t:%Y%m%d}"
    index = {"truncated": {}, "archives": {}, "starts": {day: [0.0] + [None] * 23}}
    archives = {}

    def store(kind, raw):
        archive, name = _july2026.members("BTC", t)[kind]
        packed = lzma.compress(raw, preset=0)
        index["archives"][archive] = {"order": [0], "sizes": {day: [len(packed)]}}
        archives[archive] = tar_bytes([(name, packed)])

    # A rewind immediately after cutoff matters. A later one lies
    # beyond this short fetch's lookahead, as for order statuses.
    stamps = ["00:00", "00:59", "01:00", "00:58" if restart is True else "01:01", "00:57"]
    lines = [(f'{{"block_number":{i},"block_time":"2026-07-19T00:{stamp}","user":"0x01",'
              f'"oid":{i},"coin":"BTC","raw_book_diff":"remove"}}\n').encode() for i, stamp in enumerate(stamps)]
    if restart == "missing":
        lines[3] = b"{}\n"
    elif restart == "later":
        lines[4] = b"{}\n"
    store("book_diffs", b"".join(lines))
    store("trades", b"")
    store("order_statuses", b"".join(((int(t.timestamp()) + s) * 10**9).to_bytes(8, "little") + bytes(62)
                                     for s in (0, 59, 60, 61)))
    monkeypatch.setattr(_july2026, "index", lambda: index)
    monkeypatch.setattr(data._Http, "open", lambda self, url, span: io.BytesIO(archives[url.split("/")[-2]]))
    monkeypatch.setattr(data, "_CHUNK", len(lines[0]) * split)

    def fetch():
        return data.fetch_july_2026("BTC", start, minutes=1, dest=tmp_path)

    if restart is True or restart == "missing":
        reason = "back in time" if restart is True else "without a block time"
        with pytest.raises(data.DatasetError, match=reason):
            fetch()
        assert not list(tmp_path.iterdir())
    else:
        assert len(gzip.decompress(Path(fetch()[0]).read_bytes()).splitlines()) == 2
