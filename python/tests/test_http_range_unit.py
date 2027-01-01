"""Content-Range unit names are case-insensitive."""

import io
import urllib.request

import pytest

from hyperghost import data


@pytest.mark.parametrize("unit", ["bytes", "Bytes", "BYTES", "bYtEs", "items"])
def test_only_byte_ranges_are_accepted_in_any_case(monkeypatch, unit):
    reply = io.BytesIO(b"abcd")
    reply.status = 206
    reply.headers = {"Content-Range": f"{unit} 10-13/30", "Content-Length": "4"}
    monkeypatch.setattr(urllib.request, "urlopen", lambda *a, **kw: reply)
    http = data._Http(1)
    url = "https://fixture.invalid/source"
    if unit == "items":
        with pytest.raises(data.FetchError, match="Content-Range"):
            http.read_range(url, 10, 13)
        assert http.bytes == 0
    else:
        assert http.read_range(url, 10, 13) == b"abcd"
        assert http.bytes == 4
    assert reply.closed
