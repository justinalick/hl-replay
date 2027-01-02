"""Stop the transfer even when parsing fails before the requested cutoff."""

import gzip
import io
import json
import unittest
from unittest.mock import Mock, patch

if __package__:
    from . import extract_oxford_fixture as ox
else:
    import extract_oxford_fixture as ox


class CleanupTests(unittest.TestCase):
    def test_bad_json_stops_producer_and_closes_pipe(self):
        payload = gzip.compress(b"not JSON\n")
        for reader, args in [(ox.stream_diffs, (1, (set(), set(), {}, set()))),
                             (ox.stream_trades, (0, 1))]:
            process = Mock(stdout=io.BytesIO(payload))
            with self.subTest(reader=reader.__name__), \
                    patch.object(ox, "find_tar_member", return_value=(0, len(payload))), \
                    patch.object(ox, "curl", return_value=process):
                with self.assertRaises(json.JSONDecodeError):
                    reader("BTC", "20251201", 0, *args)
                process.kill.assert_called_once()
                process.wait.assert_called_once()
                self.assertTrue(process.stdout.closed)

    def test_successful_early_stop_also_releases_pipe(self):
        payload = gzip.compress(b'{"coin":"BTC","oid":2,"raw_book_diff":"remove"}\n')
        process = Mock(stdout=io.BytesIO(payload))
        with patch.object(ox, "find_tar_member", return_value=(0, len(payload))), \
                patch.object(ox, "curl", return_value=process):
            self.assertEqual(ox.stream_diffs("BTC", "20251201", 0, 1, (set(), set(), {}, set()))[2], "remove")
        process.kill.assert_called_once()
        process.wait.assert_called_once()
        self.assertTrue(process.stdout.closed)
