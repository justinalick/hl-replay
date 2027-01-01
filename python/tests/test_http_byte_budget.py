"""HTTP byte budgets must account for the bytes needed to finish a window."""

import io
import tarfile
import urllib.request
import zlib

import pytest

from hyperghost import data


def test_budget_can_end_inside_the_final_diff_read(tmp_path, monkeypatch):
    # A complete window in the first gzip block, followed by the rest
    # of the hour. Only the first block fits in the remaining budget.
    stop = b'{"coin":"BTC","oid":9,"raw_book_diff":"remove"}\n'
    gz = zlib.compressobj(wbits=31)
    prefix = gz.compress(stop) + gz.flush(zlib.Z_SYNC_FLUSH)
    member = prefix + gz.compress(stop * 200) + gz.flush()
    info = tarfile.TarInfo("diffs.gz")
    info.size = len(member)
    archive = info.tobuf() + member

    def serve(req, timeout):
        first, last = map(int, req.get_header("Range")[6:].split("-"))
        reply = io.BytesIO(archive[first:last + 1])
        reply.status = 206
        reply.headers = {"Content-Range": f"bytes {first}-{last}/{len(archive)}",
                         "Content-Length": str(last - first + 1)}
        return reply

    monkeypatch.setattr(urllib.request, "urlopen", serve)
    limit = 512 + len(prefix)
    http = data._Http(1, max_bytes=limit)
    result = data._stream_diffs(http, "https://fixture.invalid/a.tar", info.name, "BTC",
                                0, set(), set(), {}, set(), tmp_path / "out.gz", 1)
    assert result["stopped_at"] == "remove"
    assert (http.requests, http.bytes) == (2, limit)


@pytest.mark.parametrize("length", [None, 97, 98, 65536])
def test_budget_distinguishes_exact_eof_from_excess(monkeypatch, length):
    payload = b"x" * (length or 97)
    reply = io.BytesIO(payload)
    reply.status = 200
    reply.headers = {} if length is None else {"Content-Length": str(length)}
    monkeypatch.setattr(urllib.request, "urlopen", lambda *a, **kw: reply)
    http = data._Http(1, max_bytes=97)
    with http.open("https://fixture.invalid/a.tar.xz") as body:
        if len(payload) == 97:
            assert body.read_all() == payload
            assert http.bytes == 97
        else:
            with pytest.raises(data.FetchError, match="max_bytes"):
                body.read_all()
            assert http.bytes == 98
    assert reply.closed
