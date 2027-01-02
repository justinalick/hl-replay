"""A connection can end between the range headers and the last body byte."""

import io
import tempfile
import unittest
from http.client import HTTPResponse
from pathlib import Path
from unittest.mock import Mock, patch

if __package__:
    from . import index_july_2026 as index
else:
    import index_july_2026 as index


def response(size, length=512):
    sock = Mock()
    sock.makefile.return_value = io.BytesIO(
        b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-511/1024\r\n"
        + (b"" if length is None else f"Content-Length: {length}\r\n".encode()) + b"\r\n" + bytes(size))
    result = HTTPResponse(sock)
    result.begin()
    return result


class RangeRetry(unittest.TestCase):
    def test_short_transport(self):
        for n, length in [(0, 512), (511, 512), (512, 512), (511, None), (512, None)]:
            with self.subTest(n=n, length=length), tempfile.TemporaryDirectory() as tmp:
                replies = [response(n, length)]
                if n < 512:
                    replies.append(response(512))
                for reply in replies:
                    self.addCleanup(reply.close)
                with patch.object(index.urllib.request, "urlopen", side_effect=replies) as open_url, \
                        patch.object(index.time, "sleep") as sleep:
                    index.walk("test", Path(tmp))
                self.assertEqual((Path(tmp) / "test.tsv").read_bytes(), b"end\t0\t0\n")
                self.assertEqual(sleep.call_count, len(replies) - 1)
                self.assertTrue(all(r.closed for r in replies))
                self.assertEqual([c.args[0].get_header("Range") for c in open_url.call_args_list],
                                 ["bytes=0-511"] * len(replies))

    def test_exhausted_or_wrong_length(self):
        for length, attempts in [(511, 1), (512, 20)]:
            with self.subTest(length=length), tempfile.TemporaryDirectory() as tmp:
                replies = [response(511, length) for _ in range(attempts)]
                for reply in replies:
                    self.addCleanup(reply.close)
                with patch.object(index.urllib.request, "urlopen", side_effect=replies) as open_url, \
                        patch.object(index.time, "sleep"), self.assertRaises(SystemExit):
                    index.walk("test", Path(tmp))
                self.assertEqual(open_url.call_count, attempts)
                self.assertTrue(all(r.closed for r in replies))
                self.assertEqual((Path(tmp) / "test.tsv").read_bytes(), b"")
