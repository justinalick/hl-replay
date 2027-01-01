"""An input day must have a single weight in both gain and calibration."""
import json
from pathlib import Path
import sys
from types import SimpleNamespace

import pytest

pytest.importorskip("numpy")
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import order_outcomes


def test_report_rejects_duplicate_score_before_inference(tmp_path):
    row = {"day": "20260726", "coin": "BTC", "model": "first", "horizon": 10}
    src = tmp_path / "scores.json"
    src.write_text(json.dumps({"scores": [row, row]}))
    with pytest.raises(SystemExit, match="duplicate.*BTC.*20260726"):
        order_outcomes.report(SimpleNamespace(scores=str(src), out=None))
