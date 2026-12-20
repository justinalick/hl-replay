"""Differential and failure tests for the independent M14 streaming reducer."""

import gzip
import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCALES = {"BTC": (1, 5), "ETH": (2, 4), "SOL": (4, 2)}
HEADER = "instant_ns,side,px,ahead,total,back,fill_ns,mid_1s,mid_10s,mid_60s,anomalies"
MANIFEST = "coin\tdate\thour\tstatus\tbook_diffs_sha256\torder_statuses_sha256\ttrades_sha256\n"
NS = 1_000_000_000


def hour(coin, number):
    """Two sides on the M14 grid, in the Rust example's output order."""
    px_decimals, sz_decimals = SCALES[coin]
    yield (f"# coin={coin} date=20251202 hour={number:02d} "
           f"px_decimals={px_decimals} sz_decimals={sz_decimals}")
    yield HEADER
    for i in range(353):
        instant = i * 10 * NS
        for j, side in enumerate("ba"):
            px = 1_000_000 + 2 * j
            ahead = [0]
            if coin == "BTC":
                total = 2_000_000 + number * 1000 + i
                if i == j == 0:
                    # One dollar per lot on this bid, either side of each edge.
                    for edge in (10_000, 100_000, 1_000_000):
                        ahead.extend([edge - 1, edge, edge + 1])
            elif coin == "ETH":
                total = 12345  # Both terciles tie.
            else:
                # Two twins per level plus one extra at the end. The upper
                # tercile interpolates across distinct depths above 2**53.
                total = 2**53 + (2 * i + j) * 8
                if i == 352 and j == 1:
                    ahead.append(1)
            for k, size in enumerate([*ahead, total]):
                back = int(size == total)
                fill = "" if back else instant + (1, 10, 60)[k % 3] * NS
                mid = "" if i == 1 else "1000001.5"
                yield f"{instant},{side},{px},{size},{total},{back},{fill},1000001,{mid},1000002,{int(i == 4)}"


def entry(coin="BTC", number=0):
    return f"{coin}\t20251202\t{number}\tok" + ("\t" + "a" * 64) * 3 + "\n"


class StreamTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.twins = self.root / "twins"
        self.twins.mkdir()
        self.tsv = self.root / "hours.tsv"
        self.tsv.write_text(MANIFEST + entry())
        self.out = self.root / "reduced"
        self.btc = self.write_hour("BTC", 0)

    def write_hour(self, coin, number):
        path = self.twins / f"{coin}_20251202_{number:02d}.csv.gz"
        path.write_bytes(gzip.compress(("\n".join(hour(coin, number)) + "\n").encode()))
        return path

    def cli(self, frozen=False):
        script = ["queue_value.py", "sums"] if frozen else ["queue_value_stream.py"]
        dest = self.root / "reference.json" if frozen else self.out
        return subprocess.run(
            [sys.executable, "-B", HERE / script[0], *script[1:], self.twins,
             "--hours", self.tsv, "--out", dest],
            cwd=self.root, capture_output=True, text=True, check=False,
        )

    def rejected(self):
        before = set(self.root.rglob("*"))
        result = self.cli()
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue(result.stderr)
        self.assertNotIn("Traceback", result.stderr)
        self.assertEqual(set(self.root.rglob("*")), before)

    def test_exact_reference_bytes(self):
        keys = [("SOL", 0), ("BTC", 1), ("ETH", 0), ("BTC", 0)]
        for coin, number in keys[:-1]:
            self.write_hour(coin, number)
        self.tsv.write_text(MANIFEST + "".join(entry(*key) for key in keys)
                            + "SOL\t20251202\t2\texcluded:member_ends_early\t-\t-\t-\n")
        for frozen in (True, False):
            result = self.cli(frozen)
            self.assertEqual(result.returncode, 0, result.stderr)
        reference = (self.root / "reference.json").read_bytes()
        self.assertEqual((self.out / "sums.json").read_bytes(), reference)
        audit = json.loads((self.out / "audit.json").read_bytes())
        self.assertEqual(audit["hours_sha256"], hashlib.sha256(self.tsv.read_bytes()).hexdigest())
        self.assertEqual(audit["sums_sha256"], hashlib.sha256(reference).hexdigest())
        self.assertEqual(len(audit["inputs"]), len(keys))
        for path in self.twins.glob("*.csv.gz"):
            record = audit["inputs"][path.name.removesuffix(".csv.gz")]
            compressed = path.read_bytes()
            self.assertEqual(record["sha256"], hashlib.sha256(compressed).hexdigest())
            self.assertEqual(record["twins"], len(gzip.decompress(compressed).splitlines()) - 2)
            self.assertEqual(record["twins_without_mid"], 4)
            self.assertEqual(record["anomalies"], 4)
        data = json.loads(reference)
        self.assertEqual(data["terciles_lots"]["ETH"], [12345, 12345])
        upper = data["terciles_lots"]["SOL"][1]
        self.assertLess(2**53 + 470 * 8, upper)
        self.assertLess(upper, 2**53 + 471 * 8)
        bid = data["hours"]["BTC_20251202_00"]["dollars"][0]
        self.assertEqual([bucket[0][0] for bucket in bid], [353, 3, 3, 354])
        self.assertEqual(len(data["hours"]), 4)
        for sums in data["hours"].values():
            self.assertEqual(sums["twins_without_mid"], 4)
            self.assertEqual(sums["anomalies"], 4)

    def test_rejects_corrupt_inputs_without_publication(self):
        raw = gzip.decompress(self.btc.read_bytes())
        for index, (old, new) in enumerate([
            (b"px_decimals=1", b"px_decimals=2"),
            (b"coin=BTC", b"coin=ETH"),
            (b"date=20251202", b"date=20251203"),
            (b"hour=00", b"hour=01"),
            (b"mid_10s", b"mid_1s"),
            (b"0,b,", b"0,x,"),
            (b"0,b,", b"1,b,"),
            (b"0,b,", b"3530000000000,b,"),
            (b"1000001.5", b"NaN"),
            (b"2000000,0,", b"9223372036854775808,0,"),
        ]):
            with self.subTest(change=new):
                self.out = self.root / f"bad-{index}"
                self.assertIn(old, raw)
                self.btc.write_bytes(gzip.compress(raw.replace(old, new, 1)))
                self.rejected()
        self.out = self.root / "truncated"
        self.btc.write_bytes(gzip.compress(raw)[:-5])
        self.rejected()

    def test_rejects_duplicate_or_missing_hours(self):
        for extra in (entry(), entry("ETH")):
            with self.subTest(extra=extra):
                self.tsv.write_text(MANIFEST + entry() + extra)
                self.rejected()
        self.tsv.unlink()
        self.rejected()

    def test_changed_compressed_bytes_between_passes(self):
        from unittest.mock import patch
        import queue_value_stream as reducer

        measure = reducer.measure

        def change_after_measure(files):
            result = measure(files)
            # Recompress identical rows with different gzip metadata.
            raw = gzip.decompress(self.btc.read_bytes())
            self.btc.write_bytes(gzip.compress(raw, mtime=123))
            return result

        with patch.object(reducer, "measure", change_after_measure):
            with self.assertRaisesRegex(ValueError, "changed between passes"):
                reducer.run(self.twins, self.tsv, self.out)
        self.assertEqual(set(self.root.iterdir()), {self.twins, self.tsv})

    def test_header_only_hour_is_not_silently_pooled(self):
        self.write_hour("BTC", 1)
        self.tsv.write_text(MANIFEST + entry() + entry("BTC", 1))
        headers = gzip.decompress(self.btc.read_bytes()).splitlines(keepends=True)[:2]
        self.btc.write_bytes(gzip.compress(b"".join(headers)))
        self.rejected()

    def test_rejects_ambiguous_names_and_trailing_gzip_damage(self):
        alias = self.btc.with_name("BTC_20251202_0.csv.gz")
        alias.write_bytes(self.btc.read_bytes())
        self.rejected()
        alias.unlink()
        self.btc.write_bytes(self.btc.read_bytes() + b"garbage")
        self.rejected()

    def test_changed_sample_rejects_publication(self):
        from unittest.mock import patch
        import queue_value_stream as reducer

        measure = reducer.measure

        def change_sample(files):
            result = measure(files)
            self.tsv.write_text(MANIFEST)
            return result

        with patch.object(reducer, "measure", change_sample):
            with self.assertRaisesRegex(ValueError, "changed during reduction"):
                reducer.run(self.twins, self.tsv, self.out)
        self.assertEqual(set(self.root.iterdir()), {self.twins, self.tsv})

    def test_preserves_existing_destination(self):
        self.out.mkdir()
        self.rejected()
        previous = self.out / "sums.json"
        previous.write_bytes(b"previous result")
        self.rejected()
        self.assertEqual(previous.read_bytes(), b"previous result")


if __name__ == "__main__":
    unittest.main()
