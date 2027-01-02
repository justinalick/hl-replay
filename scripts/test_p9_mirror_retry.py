"""Exercise a throttled July walk through urllib's HTTPError path."""

import io
import tempfile
import unittest
from email.utils import formatdate
from pathlib import Path
from unittest.mock import patch
from urllib.error import HTTPError

if __package__:
    from . import index_july_2026 as index
else:
    import index_july_2026 as index


class RetryWalk(unittest.TestCase):
    def test_retry_after(self):
        now = 1_800_000_000
        for value, delay in [
            ("4", 5), (None, 16), (formatdate(now + 17, usegmt=True), 18),
            (formatdate(now - 60, usegmt=True), 1), ("unknown", 16),
        ]:
            with self.subTest(value=value), tempfile.TemporaryDirectory() as tmp:
                headers = {} if value is None else {"Retry-After": value}
                busy = HTTPError("https://example.invalid/", 429, "busy", headers, io.BytesIO())
                end = io.BytesIO(bytes(512))
                end.status = 206
                end.headers = {"Content-Range": "bytes 0-511/1024"}
                with patch.object(index.urllib.request, "urlopen", side_effect=[busy, end]) as open_url, \
                        patch.object(index.time, "time", return_value=now), \
                        patch.object(index.time, "sleep") as sleep:
                    index.walk("fixture", Path(tmp))
                sleep.assert_called_once_with(delay)
                self.assertEqual([c.args[0].get_header("Range") for c in open_url.call_args_list],
                                 ["bytes=0-511"] * 2)
                self.assertTrue(busy.closed and end.closed)
                self.assertEqual((Path(tmp) / "fixture.tsv").read_bytes(), b"end\t0\t0\n")
