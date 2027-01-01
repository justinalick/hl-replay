"""A failed constructor has no caller-owned source to close."""

import io
from types import SimpleNamespace

import pytest

from hyperghost import _july2026, data


@pytest.mark.parametrize("header", [b"partial", bytes(512), b"!" * 512, None])
def test_failed_header_releases_body(header):
    class Body(io.BytesIO):
        def read(self, n):
            if header is None:
                raise OSError("interrupted")
            return super().read(n)

    body = Body(header or b"")
    http = SimpleNamespace(open=lambda *_: body)
    with pytest.raises(OSError if header is None else data.FetchError):
        _july2026._Xz(http, "local", "wanted", 0, 5, data.FetchError, data._tar_header)
    assert body.closed
