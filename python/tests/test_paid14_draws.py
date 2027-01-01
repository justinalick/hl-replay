"""All three paid-order comparisons are available from the summary."""
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import fidelity_paid as paid


def test_report_draws_once_per_summary(monkeypatch, tmp_path):
    calls = []

    def draw(cells, num, den):
        calls.append((num, den))
        return [0.4, 0.6]

    monkeypatch.setattr(paid, "clock_boot", draw)
    paid.report(ROOT / "study/fidelity-paid/paid_sums_utc.json.gz", tmp_path / "report.json")
    # stats() estimates each of its five metrics exactly once per group.
    assert calls.count(("twin", "real")) == calls.count(("top", "real"))
    assert len(calls) == 5 * calls.count(("zero", "real"))
