"""A trigger can put a smaller oid last in an otherwise quiet window."""
import gzip
import io
import json
import runpy
import shutil
import sys
from types import SimpleNamespace

import pytest

from hyperghost import data
from test_data import EXTRACTOR, RECORD, START, write_archives


@pytest.mark.parametrize("reader", ["fetch", "mirror"])
@pytest.mark.parametrize("last", [49, 50, 59])
def test_last_add_is_not_the_highest_oid(tmp_path, monkeypatch, reader, last):
    def status(t, oid, code=1):
        stop = int(code == 9)
        return RECORD.pack(t * 10**9, 1, 0, code, 1, 100, 1, oid, 0, 0, 0, stop,
                           0, 0, 0, 5 * stop, 3 * stop, 100 * stop, 1)

    statuses = gzip.compress(status(0, 20) + status(48, 5, 9) + status(last, 7, 9) + status(60, 21))
    diffs = gzip.compress(b"".join(
        b'{"user":"0x1","oid":%d,"coin":"BTC","side":"A","px":"100","raw_book_diff":{"new":{"sz":"1"}}}\n'
        % oid for oid in (20, 5, 7, 21)))
    trades = gzip.compress(b"")
    out = tmp_path / "out"
    if reader == "fetch":
        write_archives(tmp_path, statuses, diffs, trades)

        class Body(io.BytesIO):
            read_all = io.BytesIO.read

        def opened(self, url, byte_range=None):
            raw = (tmp_path / "files" / url.split("/")[-2] / "content").read_bytes()
            return Body(raw if byte_range is None else raw[byte_range[0]:byte_range[1] + 1])

        monkeypatch.setattr(data._Http, "open", opened)

        def extract():
            data.fetch_oxford("BTC", START, minutes=1, dest=out)
    else:
        if not EXTRACTOR.is_file():
            pytest.skip("source extractor unavailable")
        for sub, raw in [("orders/20251201/btc_00.data.gz", statuses),
                         ("book_diffs/20251201/ex0.gz", diffs), ("trades/20251201/0.gz", trades)]:
            path = tmp_path / sub
            path.parent.mkdir(parents=True)
            path.write_bytes(raw)
        monkeypatch.setattr(shutil, "disk_usage", lambda path: SimpleNamespace(free=3 * 1024**3))
        monkeypatch.setattr(sys, "argv", [str(EXTRACTOR), "--seconds", "60", "--out", str(out),
                                         "--mirror", str(tmp_path)])
        extract = runpy.run_path(str(EXTRACTOR))["main"]

    if last < 50:
        with pytest.raises((data.FetchError, SystemExit), match="diffs stop"):
            extract()
        return
    extract()
    manifest = json.loads(next(out.rglob("*_manifest.json")).read_text())
    assert manifest["max_open_oid_in_window"] == 20
    assert manifest["book_diffs"]["records"] == 3
    assert manifest["book_diffs"]["non_monotone_new_oids"] == 2
