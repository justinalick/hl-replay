"""Range responses parsed by the standard library, with no sockets."""

import io
import urllib.request
from http.client import HTTPResponse
from types import SimpleNamespace

import pytest

from hyperghost import data


URL = "https://fixture.invalid/archive.tar"


def response(monkeypatch, payload, *, length=None, total="30"):
    head = f"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 10-13/{total}\r\n"
    if length is None:
        head += "Transfer-Encoding: chunked\r\n"
        payload = b"%x\r\n" % len(payload) + payload + b"\r\n0\r\n\r\n"
    else:
        head += f"Content-Length: {length}\r\n"
    wire = io.BytesIO(head.encode() + b"\r\n" + payload)
    reply = HTTPResponse(SimpleNamespace(makefile=lambda mode: wire))
    reply.begin()

    def open_request(req, timeout):
        assert req.get_header("Range") == "bytes=10-13"
        return reply

    monkeypatch.setattr(urllib.request, "urlopen", open_request)
    return reply


@pytest.mark.parametrize("length", [3, 5])
def test_conflicting_length_refused_before_streaming_a_prefix(monkeypatch, length):
    reply = response(monkeypatch, b"abcde", length=length)
    http = data._Http(1)
    with pytest.raises(data.FetchError, match="Content-Length"):
        with http.open(URL, (10, 13)) as body:
            body.read(1)
    assert reply.closed and http.bytes == 0


def test_long_chunked_range_stops_at_first_excess_byte(monkeypatch):
    reply = response(monkeypatch, b"x" * (1 << 18))
    http = data._Http(1)
    with pytest.raises(data.FetchError, match="range"):
        http.read_range(URL, 10, 13)
    assert reply.closed and http.bytes == 5


def test_long_chunked_member_is_refused_even_for_exact_size_read(monkeypatch):
    reply = response(monkeypatch, b"abcde")
    http = data._Http(1)
    member = data._Member(http, URL, 10, 4)
    try:
        with pytest.raises(data.FetchError, match="range"):
            member.read()
    finally:
        member.close()
    assert reply.closed and http.bytes == 5


@pytest.mark.parametrize("length", [None, 4, "004 "])
def test_exact_range_and_early_stop(monkeypatch, length):
    http = data._Http(1)
    reply = response(monkeypatch, b"abcd", length=length, total="*")
    assert http.read_range(URL, 10, 13) == b"abcd"
    assert reply.closed and http.bytes == 4
    reply = response(monkeypatch, b"abcd", length=length)
    with http.open(URL, (10, 13)) as body:
        assert body.read(2) == b"ab"
    assert reply.closed and http.bytes == 6


def test_short_chunked_range_still_fails(monkeypatch):
    reply = response(monkeypatch, b"abc")
    http = data._Http(1)
    with pytest.raises(data.FetchError, match="short|ended"):
        http.read_range(URL, 10, 13)
    assert reply.closed and http.bytes == 3
