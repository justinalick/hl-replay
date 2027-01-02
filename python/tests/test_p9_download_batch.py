"""Oxford JSON Lines exports keep their original gzip bytes with fewer calls."""

import gzip
import io
from pathlib import Path

import pytest

from hyperghost import data
from test_data import RECORD, START, gz, write_archives


def reference(raw, level):
    buf = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=buf, mtime=0, compresslevel=level) as gz:
        for line in raw.splitlines(keepends=True):
            gz.write(line)
    return buf.getvalue()


@pytest.mark.parametrize("level", [0, 1, 9])
def test_json_line_batches(tmp_path, level, monkeypatch):
    def row(t, oid):
        return RECORD.pack((1764547200 + t) * 10**9, 0, 0, 1, 0, 0, 0, oid, *([0] * 11))

    trade = (b'{"coin":"BTC","side":"B","time":"2025-12-01T00:00:15","px":"10","sz":"1",'
             b'"side_info":[{"oid":3,"twap_id":null},{"oid":1,"twap_id":null}]}\n')
    diff = b'{"coin":"BTC","oid":1,"raw_book_diff":{"update":{"newSz":"1"}}}\n'
    add = b'{"coin":"BTC","oid":%d,"raw_book_diff":{"new":{"sz":"1"}}}\n'
    records = diff * 2000 + add % 2
    trades = trade * 2000
    write_archives(tmp_path, gz(row(0, 1) + row(59, 2) + row(60, 3)),
                   gz(records + add % 3), gz(trades))

    class Body(io.BytesIO):
        read_all = io.BytesIO.read

    def opened(self, url, byte_range=None):
        raw = (tmp_path / "files" / url.split("/")[-2] / "content").read_bytes()
        return Body(raw if byte_range is None else raw[byte_range[0]:byte_range[1] + 1])

    monkeypatch.setattr(data._Http, "open", opened)
    calls = {}
    write = data._GzipOut.write

    def counted(self, b):
        name = Path(self.fh.name).name
        calls[name] = calls.get(name, 0) + 1
        write(self, b)

    monkeypatch.setattr(data._GzipOut, "write", counted)
    paths = data.fetch_oxford("BTC", START, minutes=1, dest=tmp_path, compresslevel=level)
    for path, raw in [(Path(paths[0]), records), (Path(paths[2]), trades)]:
        compressed = path.read_bytes()
        assert compressed == reference(raw, level)
        if level:
            assert calls[path.name] <= 1 + len(raw) // 65536


def test_failed_final_batch_closes_both_files(tmp_path, monkeypatch):
    out = data._GzipOut(tmp_path / "diffs.gz", 1)
    out.write_line(b"{}")

    def fail(batch):
        raise OSError("disk full")

    monkeypatch.setattr(out, "write", fail)
    with pytest.raises(OSError, match="disk full"):
        out.close()
    assert out.gz.closed and out.fh.closed
