"""A cutoff in the last compressed chunk still requires a complete trailer."""

import gzip
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

if __package__:
    from . import extract_oxford_fixture as ox
    from .test_extract_oxford_gzip import START, TRADE, extract
else:
    import extract_oxford_fixture as ox
    from test_extract_oxford_gzip import START, TRADE, extract


class TrailerTests(unittest.TestCase):
    def test_trade_lookahead_and_diff_stop(self):
        for reader, row, args in [
            (ox.stream_trades, TRADE.replace(b"00:00:00", b"00:00:31"), (START, START + 1)),
            (ox.stream_diffs, b'{"coin":"BTC","oid":2,"raw_book_diff":"remove"}\n',
             (1, (set(), set(), {}, set()))),
        ]:
            for prefix in (b"", gzip.compress(b"")):
                payload = prefix + gzip.compress(row)
                with self.subTest(reader=reader.__name__, prefix=len(prefix)):
                    with self.assertRaisesRegex(SystemExit, "truncated"):
                        extract(payload[:-1], reader, *args)
                    self.assertEqual(extract(payload, reader, *args)[0], [])
                    with patch.object(ox, "CHUNK", len(payload) - 8):
                        self.assertEqual(extract(payload, reader, *args)[0], [])

    def test_status_cut_in_mirror_and_direct_tar(self):
        def record(ts):
            return ox.RECORD.pack(ts, 0, 0, 1, 0, 0, 0, 42, *([0] * 11))

        raw = gzip.compress(record(START) + record(START + 10**9))
        name = "20251201/btc_00.data.gz"
        with tempfile.TemporaryDirectory() as folder, patch.object(ox, "MIRROR", Path(folder)):
            path = Path(folder) / "orders" / name
            path.parent.mkdir(parents=True)
            path.write_bytes(raw[:-1])
            with self.assertRaisesRegex(SystemExit, "truncated"):
                ox.stream_statuses("BTC", "20251201", 0, 1)
            path.write_bytes(raw)
            self.assertEqual(ox.stream_statuses("BTC", "20251201", 0, 1)[0], [record(START)])
        head = tarfile.TarInfo(name)
        head.size = len(raw) - 1
        with self.assertRaisesRegex(SystemExit, "truncated"):
            ox.read_status_tar(iter([head.tobuf() + raw[:-1]]), name, 1)
        head.size = len(raw)
        self.assertEqual(ox.read_status_tar(iter([head.tobuf() + raw[:-8]]), name, 1)[0],
                         [record(START)])
