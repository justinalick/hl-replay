"""Offline checks for the Oxford extractor's order-status window."""

import gzip
import io
import unittest

from extract_oxford_fixture import RECORD, statuses_from


def record(ts, status, oid):
    fields = list(RECORD.unpack(bytes(RECORD.size)))
    fields[0], fields[3], fields[7] = ts, status, oid
    return RECORD.pack(*fields)


class StatusWindow(unittest.TestCase):
    def test_rejected_first_status_anchors_window_and_cutoff_is_exclusive(self):
        start = 1_700_000_000_000_000_001
        cutoff = start + 1_000_000_000
        accepted = record(cutoff - 1, 1, 12)
        data = record(start, 3, 11) + accepted + record(cutoff, 1, 13)
        with io.BytesIO(gzip.compress(data)) as stream:
            self.assertEqual(
                statuses_from(stream, 1),
                ([accepted], start, cutoff, {12: cutoff - 1}),
            )
