"""One indexed hourly member may contain several XZ streams."""

import io
import lzma
from types import SimpleNamespace

import pytest

from hyperghost import _july2026, data


def decode(raw, chunk):
    class Body(io.BytesIO):
        def read(self, n):
            return super().read(min(n, chunk))

    http = SimpleNamespace(open=lambda *_: Body(bytes(512) + raw))
    src = _july2026._Xz(http, "url", "hour", 0, len(raw), data.FetchError, lambda _: ("hour", len(raw)))
    try:
        return b"".join(src)
    finally:
        src.close()


@pytest.mark.parametrize("chunk", [1, 7, 64, 65536])
@pytest.mark.parametrize("padding", [b"", bytes(4)])
def test_all_streams_across_read_boundaries(chunk, padding):
    raw = lzma.compress(b"first") + padding + lzma.compress(b"second") + padding
    assert decode(raw, chunk) == b"firstsecond"


@pytest.mark.parametrize("tail", [b"\0", lzma.compress(b"second")[:-1]])
def test_incomplete_tail(tail):
    with pytest.raises(data.FetchError, match="truncated|padding"):
        decode(lzma.compress(b"first") + tail, 65536)
