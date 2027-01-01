"""Check the paired benchmark decision independently of host speed."""

import unittest

if __package__:
    from .bench_paired import compare
else:
    from bench_paired import compare


def pairs(*times):
    def result(t):
        return {"work": {"cpu_ns": t, "digest": "same"}}

    return [(result(100), result(t)) for t in times]


class PairedBenchmark(unittest.TestCase):
    def test_consistent_slowdown(self):
        runs = pairs(116, 118, 121, 117, 50)
        self.assertTrue(compare(runs, 0.15)["work"]["regression"])
        self.assertFalse(compare(runs, None)["work"]["regression"])
        self.assertFalse(compare(pairs(100, 100, 100, 100, 500), 0.15)["work"]["regression"])
        self.assertFalse(compare(pairs(115, 115, 115, 115, 115), 0.15)["work"]["regression"])

    def test_consistency_across_samples_and_builds(self):
        for side in (0, 1):
            runs = pairs(100, 100, 100)
            runs[1][side]["work"]["digest"] = "changed"
            with self.assertRaisesRegex(ValueError, "work output differs"):
                compare(runs, None)
