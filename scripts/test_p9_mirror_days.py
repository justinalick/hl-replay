"""Repeated day arguments should reuse the same Oxford manifest."""

import io
import json
import lzma
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

if __package__:
    from . import mirror_oxford as mirror
else:
    import mirror_oxford as mirror


class MirrorDays(unittest.TestCase):
    def test_same_days(self):
        first, second = "20251201", "20251202"
        stream = io.BytesIO()
        with tarfile.open(fileobj=stream, mode="w") as tar:
            for day in (first, second):
                for h in range(24):
                    entry = tarfile.TarInfo(f"{day}/btc_{h:02}.data.gz")
                    entry.size = 1
                    tar.addfile(entry, io.BytesIO(b"x"))
        raw = lzma.compress(stream.getvalue(), preset=0)

        with tempfile.TemporaryDirectory() as tmp, \
                patch.object(mirror, "get_range", return_value=raw) as fetch, \
                patch.object(mirror, "sizes", return_value={mirror.XZ["btc_orders"]: len(raw)}) as sizes, \
                patch.object(mirror, "log"):
            manifest = Path(tmp) / "btc_orders.manifest.json"

            def run(days):
                args = ["mirror", "--out", tmp, "--days", days, "--only", "btc_orders"]
                with patch.object(sys, "argv", args):
                    mirror.main()
                return manifest.read_bytes()

            run(first)
            expected = run(f"{second},{first}")
            self.assertEqual(json.loads(expected)["days"], [first, second])
            self.assertEqual(fetch.call_count, 2)
            self.assertEqual(run(f"{first},{second}"), expected)
            for repeated in (first, second):
                with self.subTest(day=repeated):
                    result = run(f"{first},{second},{repeated}")
                    self.assertEqual(fetch.call_count, 2)
                    self.assertEqual(sizes.call_count, 2)
                    self.assertEqual(result, expected)
