"""Completing a gzip stream does not imply receiving the full trade range."""

import gzip
import io
import unittest
from unittest.mock import Mock, patch

if __package__:
    from . import extract_oxford_fixture as ox
    from .test_extract_oxford_gzip import START, TRADE
else:
    import extract_oxford_fixture as ox
    from test_extract_oxford_gzip import START, TRADE


class TradeLength(unittest.TestCase):
    def fetch(self, data, length):
        with patch.object(ox, "find_tar_member", return_value=(512, length)), \
                patch.object(ox, "curl", return_value=Mock(stdout=io.BytesIO(data))):
            return ox.stream_trades("BTC", "20251201", 0, START, START + 1)

    def test_eof_between_gzip_members_must_not_publish_a_partial_hour(self):
        first = gzip.compress(TRADE)
        second = gzip.compress(TRADE.replace(b"00:00:00", b"00:00:01"))
        total = len(first) + len(second)
        with self.assertRaisesRegex(SystemExit, "short"):
            self.fetch(first, total)
        self.assertEqual(self.fetch(first + second, total)[2], {2})
        self.assertEqual(self.fetch(first, len(first))[2], set())

    def test_lookahead_stop_need_not_receive_the_whole_range(self):
        first = gzip.compress(TRADE.replace(b"00:00:00", b"00:00:31"))
        self.assertEqual(self.fetch(first, len(first) + 100)[0], [])

    def test_excess_gzip_members_are_not_part_of_this_hour(self):
        first = gzip.compress(TRADE)
        with self.assertRaisesRegex(SystemExit, "exceeds"):
            self.fetch(first + first, len(first))
