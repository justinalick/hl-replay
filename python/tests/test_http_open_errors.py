"""Failures while opening an archive response, before a body is returned."""

import io
import urllib.error
import urllib.request
from http.client import BadStatusLine

import pytest

from hyperghost import data


@pytest.mark.parametrize("failure", [BadStatusLine("bad status"), TimeoutError("timeout"),
                                     urllib.error.URLError("bad address")])
def test_node_manifest_open_failure_keeps_the_archive_context(monkeypatch, tmp_path, failure):
    def fail(req, timeout):
        raise failure

    monkeypatch.setattr(urllib.request, "urlopen", fail)
    with pytest.raises(data.FetchError, match="no archive btc-2026-12-16") as exc:
        data.fetch_node("BTC", "2026-12-16", tmp_path, base_url="https://fixture.invalid")
    assert exc.value.__cause__.__cause__ is failure
    assert not list(tmp_path.iterdir())


def test_error_response_closes_while_exception_is_retained(monkeypatch):
    url = "https://fixture.invalid/source"
    stream = io.BytesIO(b"unavailable")
    error = urllib.error.HTTPError(url, 503, "Unavailable", {}, stream)

    def fail(req, timeout):
        raise error

    monkeypatch.setattr(urllib.request, "urlopen", fail)
    http = data._Http(1)
    with pytest.raises(data.FetchError, match="HTTP 503 Unavailable") as exc:
        http.open(url)
    assert exc.value.__cause__ is error
    assert stream.closed
    assert (http.requests, http.bytes) == (1, 0)
