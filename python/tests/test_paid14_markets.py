"""Per-market rows must not change the defined three-market cohort."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from fidelity_paid import is_perp


def test_paid_markets_match_report_legend():
    assert all(is_perp(c) for c in ("BTC", "ETH", "SOL"))
    assert not is_perp("HYPE")
    assert not is_perp("xyz:GOLD")
