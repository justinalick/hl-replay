"""Exact lot counts determine which side of a band edge a twin occupies."""
import sys
from pathlib import Path

import pytest

pytest.importorskip("numpy")
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from queue_value import band


def test_historical_band_boundaries():
    total = 2**53
    for k in range(1, 5):
        below = (k * total - 1) // 5
        assert band(dict(ahead=str(below), total=str(total), back="0")) == k - 1
        assert band(dict(ahead=str(below + 1), total=str(total), back="0")) == k
        assert band(dict(ahead=str(k), total="5", back="0")) == k
    assert band(dict(ahead="5", total="5", back="1")) == 5
