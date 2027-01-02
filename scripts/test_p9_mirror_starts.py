"""Index the same first block time across XZ stream and range boundaries."""

import json
import lzma
import struct
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

if __package__:
    from . import index_july_2026 as index
else:
    import index_july_2026 as index


class FirstBlocks(unittest.TestCase):
    def build(self, work, body):
        name = "sol_orders_202607.tar"
        end = 512 + (len(body) + 511) // 512 * 512
        (work / f"{name}.tsv").write_text(
            f"./20260701/sol_00.data.xz\t0\t{len(body)}\nend\t{end}\t0\n")
        reads = []

        def get(archive, bounds=None):
            if archive == "census.json":
                return json.dumps({"truncated": []})
            self.assertEqual(archive, name)
            first, last = bounds
            self.assertLess(last, 512 + len(body))
            reads.append((first, last))
            return body[first - 512:last - 511]

        with patch.object(index, "ARCHIVES", [name]), patch.object(index, "get", get):
            result = index.build(work)
        self.assertEqual(result["starts"]["20260701"], [12.3] + [None] * 23)
        return reads

    def test_partition_and_resume(self):
        raw = struct.pack("<Q", 1_782_864_012_300_000_000) + bytes(62)
        for split, pad in [(8, 0), (0, 0), (3, 4), (7, 60_000)]:
            with self.subTest(split=split, pad=pad), tempfile.TemporaryDirectory() as tmp:
                body = lzma.compress(raw[:split], preset=0) + bytes(pad) + lzma.compress(raw[split:], preset=0)
                reads = self.build(Path(tmp), body)
                self.assertEqual(reads, [(512 + i, 511 + min(i + 60_000, len(body)))
                                         for i in range(0, len(body), 60_000)])
                self.assertEqual(self.build(Path(tmp), body), [])

    def test_short_timestamp_does_not_commit(self):
        for body in [lzma.compress(bytes(7)), lzma.compress(b"") + b"\0" + lzma.compress(bytes(8))]:
            with self.subTest(length=len(body)), tempfile.TemporaryDirectory() as tmp:
                with self.assertRaises(SystemExit):
                    self.build(Path(tmp), body)
                self.assertFalse((Path(tmp) / "starts.tsv").exists())
