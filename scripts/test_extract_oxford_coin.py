"""Only bypass JSON parsing for an unambiguous different coin."""

import gzip
import io
import json
import unittest
from unittest.mock import Mock, patch

if __package__:
    from . import extract_oxford_fixture as ox
else:
    import extract_oxford_fixture as ox


def extract(raw, reader, *args):
    payload = gzip.compress(raw)
    with patch.object(ox, "find_tar_member", return_value=(0, len(payload))), \
            patch.object(ox, "curl", return_value=Mock(stdout=io.BytesIO(payload))):
        return reader("BTC", "20251201", 0, *args)


class CoinTests(unittest.TestCase):
    def test_trades_keep_spaced_and_escaped_symbols_and_late_makers(self):
        trade = (b'{%s,"side":"B","time":"2025-12-01T00:00:0%d.0","px":"100","sz":"1",'
                 b'"side_info":[{"oid":1,"twap_id":null},{"oid":%d,"twap_id":null}]}\n')
        raw = (trade % (b'"coin":"ETH"', 0, 1)
               + trade % (b'"coin" : "BTC"', 0, 2)
               + trade % (b'"coin":"B\\u0054C"', 0, 3)
               + trade % (b'"co\\u0069n":"BTC"', 2, 4))
        cutoff = ox.time_ns("2025-12-01T00:00:01")
        rows, _, late, _ = extract(raw, ox.stream_trades, cutoff - 10**9, cutoff)
        self.assertEqual([ox.maker_oid(json.loads(row)) for row in rows], [2, 3])
        self.assertEqual(late, {4})

    def test_diffs_keep_escaped_coin_and_stop_on_spaced_coin(self):
        raw = (b'{"user":"0xabc","oid":1,"coin":"B\\u0054C","raw_book_diff":{"new":{"sz":"1"}}}\n'
               b'{"user":"0xabc","oid":2,"coin":"ETH","raw_book_diff":"remove"}\n'
               b'{"user":"0xabc","oid":3,"coin": "BTC","raw_book_diff":"remove"}\n')
        rows, stats, stop, _ = extract(raw, ox.stream_diffs, 1, ({1}, set(), {}, set()))
        self.assertEqual((stats["new"], stop), (1, "remove"))
        self.assertEqual(json.loads(rows[0]), {"oid": 1, "coin": "BTC", "raw_book_diff": {"new": {"sz": "1"}}})


if __name__ == "__main__":
    unittest.main()
