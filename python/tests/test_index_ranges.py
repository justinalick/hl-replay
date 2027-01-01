"""The July indexer must never record a bad range as the end of a tar."""

import io
import sys
from pathlib import Path

import pytest


@pytest.mark.parametrize("status,header,n", [
    (200, None, 512), (206, None, 512), (206, "bytes 512-1023/2048", 512),
    (206, "bytes 0-511/511", 512), (206, "bytes 0-511/*", 0),
    (206, "bytes 0-511/1024", 511), (206, "bytes 0-511/1024", 9000),
    (206, "bytes 0-511/*", 512), (206, "bytes 0-511/1024", 512),
])
def test_walk_records_only_complete_ranges(tmp_path, monkeypatch, status, header, n):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts"))
    import index_july_2026 as script

    replies = []

    def serve(req, timeout):
        response = io.BytesIO(bytes(n))
        response.status = status
        response.headers = {"Content-Range": header}
        replies.append(response)
        return response

    monkeypatch.setattr(script.urllib.request, "urlopen", serve)
    monkeypatch.setattr(script.time, "sleep", lambda _: None)
    path = tmp_path / "example.tsv"
    if n == 512 and header in ("bytes 0-511/*", "bytes 0-511/1024"):
        script.walk("example", tmp_path)
        assert path.read_text() == "end\t0\t0\n"
    else:
        with pytest.raises(SystemExit):
            script.walk("example", tmp_path)
        assert path.read_bytes() == b""
    assert all(response.closed for response in replies)
