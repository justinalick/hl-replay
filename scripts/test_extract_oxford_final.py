"""A final JSON record may end at EOF instead of a newline."""

import gzip
import io
import unittest
from unittest.mock import Mock, patch

if __package__:
    from . import extract_oxford_fixture as ox
else:
    import extract_oxford_fixture as ox


def extract(raw, reader, *args):
    payload = gzip.compress(raw)
    with patch.object(ox, "CHUNK", 7), \
            patch.object(ox, "find_tar_member", return_value=(0, len(payload))), \
            patch.object(ox, "curl", return_value=Mock(stdout=io.BytesIO(payload))):
        return reader("BTC", "20251201", 0, *args)


class FinalRecordTests(unittest.TestCase):
    def test_final_trade_counts_inside_window_and_in_lookahead(self):
        trade = (b'{"coin":"BTC","side":"B","time":"2025-12-01T00:00:00.0","px":"100","sz":"1",'
                 b'"side_info":[{"oid":1,"twap_id":null},{"oid":2,"twap_id":17}]}')
        start = ox.time_ns("2025-12-01T00:00:00")
        for ending in (b"", b"\n"):
            with self.subTest(ending=ending):
                kept = extract(trade + ending, ox.stream_trades, start, start + 1)
                self.assertEqual(kept[:3], ([trade], 1, set()))
                late = extract(trade + ending, ox.stream_trades, start - 1, start)
                self.assertEqual(late[:3], ([], 0, {2}))

    def test_final_diff_can_end_the_window(self):
        raw = (b'{"user":"0xabc","oid":1,"coin":"BTC","raw_book_diff":{"new":{"sz":"1"}}}\n'
               b'{"user":"0xabc","oid":2,"coin":"BTC","raw_book_diff":"remove"}')
        rows, _, stop, _ = extract(raw, ox.stream_diffs, 1, ({1}, set(), {}, set()))
        self.assertEqual((len(rows), stop), (1, "remove"))

    def test_eof_alone_does_not_end_the_diff_window(self):
        raw = b'{"user":"0xabc","oid":1,"coin":"BTC","raw_book_diff":"remove"}'
        with self.assertRaisesRegex(SystemExit, "before the window"):
            extract(raw, ox.stream_diffs, 1, (set(), {1}, {}, set()))


if __name__ == "__main__":
    unittest.main()
