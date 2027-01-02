"""Validate the status archive trailer when a window consumes the whole response."""

import io
import urllib.request

import pytest

from hyperghost import data
from test_data import RECORD, START, gz, write_archives


@pytest.mark.parametrize("mode", ["complete", "prefix", "truncated", "padding"])
def test_status_archive_end(tmp_path, monkeypatch, mode):
    def row(t, oid):
        return RECORD.pack(t * 10**9, 0, 0, 1, 0, 0, 0, oid, *([0] * 11))

    write_archives(tmp_path, gz(row(0, 41) + row(59, 42) + row(60, 43)),
                   gz(b'{"coin":"BTC","oid":42,"raw_book_diff":{"new":{"sz":"1"}}}\n'
                      b'{"coin":"BTC","oid":43,"raw_book_diff":{"new":{"sz":"1"}}}\n'), gz(b""))

    class Prefix(io.BytesIO):
        def read(self, n):
            assert self.tell() == 0, "a prefix fetch must not read ahead to verify the trailer"
            return super().read(min(n, len(self.getvalue()) - 1))

    def serve(req, timeout):
        raw = (tmp_path / "files" / req.full_url.split("/")[-2] / "content").read_bytes()
        if req.has_header("Range"):
            a, b = map(int, req.get_header("Range")[6:].split("-"))
            reply = io.BytesIO(raw[a:b + 1])
            reply.status = 206
            reply.headers = {"Content-Range": f"bytes {a}-{b}/{len(raw)}"}
        else:
            if mode == "truncated":
                raw = raw[:-1]
            elif mode == "padding":
                raw += bytes(1)
            reply = Prefix(raw) if mode == "prefix" else io.BytesIO(raw)
            reply.status = 200
            reply.headers = {"Content-Length": str(len(raw))}
        return reply

    monkeypatch.setattr(urllib.request, "urlopen", serve)
    dest = tmp_path / "out"
    if mode in ("complete", "prefix"):
        assert len(data.fetch_oxford("BTC", START, minutes=1, dest=dest)) == 3
    else:
        with pytest.raises(data.FetchError, match="xz"):
            data.fetch_oxford("BTC", START, minutes=1, dest=dest)
        assert not list(dest.iterdir())
