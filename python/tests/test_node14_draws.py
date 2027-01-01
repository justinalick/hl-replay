"""Markdown and JSON use exactly the same seeded sample."""
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import fidelity_node as node


def test_each_metric_drawn_once(monkeypatch, tmp_path):
    seen = set()
    original = node.clock_boot

    def count(cells, num, den):
        key = (tuple(sorted(set(c["coin"] for c in cells))), num, den)
        if len(key[0]) == 1:
            assert key not in seen
            seen.add(key)
        return original(cells, num, den, reps=100)

    monkeypatch.setattr(node, "clock_boot", count)
    node.report(ROOT / "study/fidelity-node/node_sums_utc.json.gz", tmp_path / "result.json")
    assert (("BTC",), "twin", "real") in seen
