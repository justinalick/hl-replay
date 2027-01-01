"""Gzip boundaries need not coincide with records or reads."""

import gzip
import io
import lzma
import tarfile
import unittest
from unittest.mock import Mock, patch

if __package__:
    from . import extract_oxford_fixture as ox
else:
    import extract_oxford_fixture as ox


TRADE = (b'{"coin":"BTC","side":"B","time":"2025-12-01T00:00:00.0","px":"100","sz":"1",'
         b'"side_info":[{"oid":1,"twap_id":null},{"oid":2,"twap_id":null}]}\n')
START = ox.time_ns("2025-12-01T00:00:00")


def extract(payload, reader, *args):
    with patch.object(ox, "find_tar_member", return_value=(0, len(payload))), \
            patch.object(ox, "curl", return_value=Mock(stdout=io.BytesIO(payload))):
        return reader("BTC", "20251201", 0, *args)


class GzipTests(unittest.TestCase):
    def test_trade_split_across_members_and_reads(self):
        first = gzip.compress(TRADE[:20])
        rest = gzip.compress(TRADE[20:])
        for padding in (b"", bytes(5)):
            for chunk in (len(first), len(first) + 1, ox.CHUNK):
                with self.subTest(padding=padding, chunk=chunk), patch.object(ox, "CHUNK", chunk):
                    payload = first + padding + rest + padding
                    rows, *_ = extract(payload, ox.stream_trades, START, START + 1)
                    self.assertEqual(rows, [TRADE.rstrip()])

    def test_diff_boundary_in_second_member(self):
        raw = (b'{"user":"0xabc","oid":1,"coin":"BTC","raw_book_diff":{"new":{"sz":"1"}}}\n'
               b'{"user":"0xabc","oid":2,"coin":"BTC","raw_book_diff":"remove"}\n')
        payload = gzip.compress(raw[:9]) + gzip.compress(raw[9:])
        rows, _, stop, _ = extract(payload, ox.stream_diffs, 1, ({1}, set(), {}, set()))
        self.assertEqual((len(rows), stop), (1, "remove"))

    def test_status_record_split_in_mirror_and_xz_tar(self):
        def record(ts):
            return ox.RECORD.pack(ts, 0, 0, 1, 0, 0, 0, 42, *([0] * 11))

        raw = record(START) + record(START + 10**9)
        payload = gzip.compress(raw[:17]) + gzip.compress(raw[17:])
        expected = ([record(START)], START, START + 10**9, {42: START})
        with self.subTest(source="local"):
            self.assertEqual(ox.statuses_from(io.BytesIO(payload), 1), expected)
        with self.subTest(source="tar"):
            entry = tarfile.TarInfo("20251201/btc_00.data.gz")
            entry.size = len(payload)
            archive = lzma.compress(entry.tobuf() + payload + bytes(1024))
            self.assertEqual(extract(archive, ox.stream_statuses, 1), expected)

    def test_trades_reject_truncated_trailer_at_eof(self):
        member = gzip.compress(TRADE)
        for prefix in (b"", member):
            with self.subTest(prefix=len(prefix)), self.assertRaisesRegex(SystemExit, "truncated"):
                extract(prefix + member[:-1], ox.stream_trades, START, START + 1)

    def test_lookahead_cut_does_not_read_or_validate_the_rest(self):
        boundary = gzip.compress(TRADE.replace(b"00:00:00", b"00:00:31"))
        with patch.object(ox, "CHUNK", len(boundary)):
            rows, *_ = extract(boundary + b"unread", ox.stream_trades, START, START + 1)
        self.assertEqual(rows, [])


if __name__ == "__main__":
    unittest.main()
