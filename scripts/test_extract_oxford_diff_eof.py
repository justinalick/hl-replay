"""A lost gzip suffix must not turn a partial line into the final diff."""

import gzip
import io
import unittest
from unittest.mock import Mock, patch

if __package__:
    from . import extract_oxford_fixture as ox
else:
    import extract_oxford_fixture as ox


class DiffEofTests(unittest.TestCase):
    def fetch(self, payload, length):
        with patch.object(ox, "find_tar_member", return_value=(512, length)), \
                patch.object(ox, "curl", return_value=Mock(stdout=io.BytesIO(payload))):
            return ox.stream_diffs("BTC", "20251201", 0, 1, ({1}, set(), {}, set()))

    def test_unterminated_stop_requires_the_last_stream(self):
        stop = b'{"coin":"BTC","oid":2,"raw_book_diff":{"new":{"sz":"1"}}}'
        first = gzip.compress(stop)
        rest = gzip.compress(b"\n")
        with self.assertRaisesRegex(SystemExit, "short"):
            self.fetch(first, len(first) + len(rest))
        self.assertEqual(self.fetch(first, len(first))[2], "new")
        self.assertEqual(self.fetch(first + rest, len(first) + len(rest))[2], "new")
        # A complete line can finish the window without an EOF read.
        line = gzip.compress(stop + b"\n")
        self.assertEqual(self.fetch(line, len(line) + 100)[2], "new")
