"""A valid first header must not hide an ambiguous range response."""

import io
import urllib.request
from email.message import Message
from functools import partial
from pathlib import Path

import pytest

from hyperghost import data


@pytest.mark.parametrize("reader", ["index", "package"])
@pytest.mark.parametrize("extra,valid", [
    (("content-range", "bytes 4-7/8"), False),
    (("content-range", "bytes 0-3/8"), False),
    (("content-length", "5"), False),
    (("content-length", "4"), True),
    (("content-length", "004"), True),
    (None, True),
])
def test_duplicate_range_metadata(monkeypatch, reader, extra, valid):
    headers = Message() if extra else {}
    headers["Content-Range"] = "bytes 0-3/8"
    headers["Content-Length"] = "4"
    if extra:
        headers[extra[0]] = extra[1]
    response = io.BytesIO(b"abcd")
    response.headers = headers
    response.status = 206
    monkeypatch.setattr(urllib.request, "urlopen", lambda *a, **kw: response)

    if reader == "index":
        monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts"))
        import index_july_2026
        read = partial(index_july_2026.get, "fixture.tar", (0, 3))
        error = SystemExit
    else:
        read = partial(data._Http(1).read_range, "https://fixture.invalid/a", 0, 3)
        error = data.FetchError

    if valid:
        assert read() == b"abcd"
    else:
        with pytest.raises(error, match=extra[0].title()):
            read()
    assert response.closed
