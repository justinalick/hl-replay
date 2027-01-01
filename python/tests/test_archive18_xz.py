"""The standalone extractor must read through XZ boundaries inside the status tar."""
import gzip
import io
import lzma
import runpy
from types import SimpleNamespace

import pytest

from test_data import EXTRACTOR, RECORD, tar_bytes


@pytest.mark.skipif(not EXTRACTOR.is_file(), reason="source extractor unavailable")
@pytest.mark.parametrize("split,chunk,padding", [
    (0, 1, 0), (250, 65536, 0), (520, 1, 4), (1024, 65536, 4), (1540, 65536, 0),
])
def test_extract_across_xz_streams(monkeypatch, split, chunk, padding):
    def status(t):
        return RECORD.pack(t * 10**9, 1, 0, 1, 1, 100, 1, 20 + t, *([0] * 11))

    wanted = gzip.compress(status(1) + status(2))
    raw = tar_bytes([("earlier", b"unused"), ("20251201/btc_00.data.gz", wanted)])
    payload = lzma.compress(raw)
    if split:
        payload = lzma.compress(raw[:split]) + bytes(padding) + lzma.compress(raw[split:])
    source = io.BytesIO(payload)
    process = SimpleNamespace(stdout=source, kill=source.close, wait=lambda: 0)
    stream = runpy.run_path(str(EXTRACTOR))["stream_statuses"]
    monkeypatch.setitem(stream.__globals__, "curl", lambda url: process)
    monkeypatch.setitem(stream.__globals__, "CHUNK", chunk)
    result = stream("BTC", "20251201", 0, 1)
    assert result == ([status(1)], 10**9, 2 * 10**9, {21: 10**9})
    assert source.closed


@pytest.mark.skipif(not EXTRACTOR.is_file(), reason="source extractor unavailable")
def test_bad_padding_stops_the_reader_and_closes_curl(monkeypatch):
    raw = lzma.compress(bytes(100)) + bytes(3) + lzma.compress(bytes(512))
    source = io.BytesIO(raw)
    process = SimpleNamespace(stdout=source, kill=source.close, wait=lambda: 0)
    stream = runpy.run_path(str(EXTRACTOR))["stream_statuses"]
    monkeypatch.setitem(stream.__globals__, "curl", lambda url: process)
    with pytest.raises(SystemExit, match="padding"):
        stream("BTC", "20251201", 0, 1)
    assert source.closed
