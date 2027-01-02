"""Interleave two mirrors sharing an on-disk Oxford order archive."""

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


class ConcurrentCleanup(unittest.TestCase):
    def test_peer_finishes_during_extraction(self):
        first, second = "20251201", "20251202"
        stream = io.BytesIO()
        with tarfile.open(fileobj=stream, mode="w") as tar:
            for day in (first, second):
                for h in range(24):
                    entry = tarfile.TarInfo(f"{day}/btc_{h:02}.data.gz")
                    entry.size = 1
                    tar.addfile(entry, io.BytesIO(bytes([h])))
        body = lzma.compress(stream.getvalue(), preset=0)
        for phase in ("before_open", "before_finish", None):
            for peer_day in (first, second):
                with self.subTest(phase=phase, peer=peer_day), tempfile.TemporaryDirectory() as tmp:
                    self.run_pair(Path(tmp), body, first, peer_day, phase)

    def run_pair(self, out, body, day, peer_day, phase):
        archive = mirror.XZ["btc_orders"]
        (out / archive).write_bytes(body)
        finish = mirror.finish

        def run(selection):
            args = ["mirror", "--out", str(out), "--days", selection, "--only", "btc_orders"]
            with patch.object(sys, "argv", args):
                mirror.main()
            manifest = json.loads((out / "btc_orders.manifest.json").read_text())
            self.assertEqual(manifest["days"], [selection])
            self.assertFalse((out / archive).exists())
            for h in range(24):
                path = out / "orders" / selection / f"btc_{h:02}.data.gz"
                self.assertEqual(path.read_bytes(), bytes([h]))

        def interleave(point):
            nonlocal phase
            if phase == point:
                phase = None
                run(peer_day)

        def log(message):
            if "extracting" in message:
                interleave("before_open")

        def publish(*args):
            interleave("before_finish")
            finish(*args)

        expected_fetches = int(phase == "before_open" and peer_day != day)
        with patch.object(mirror, "get_range", return_value=body) as fetch, \
                patch.object(mirror, "sizes", return_value={archive: len(body)}), \
                patch.object(mirror, "finish", publish), patch.object(mirror, "log", log):
            run(day)
            self.assertEqual(fetch.call_count, expected_fetches)
