"""The daily queue contrast needs front and back observations on each side."""
import json
from pathlib import Path
import sys
from types import SimpleNamespace

import pytest

np = pytest.importorskip("numpy")
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import queue_value as q


def test_missing_ask_side_within_day(tmp_path, capsys):
    data = json.loads((ROOT / "study/m14/sums.json").read_text())
    day = min(k.split("_")[1] for k in data["hours"])
    for k, h in data["hours"].items():
        if k.startswith("SOL_" + day):
            for tercile in h["cells"][1]:
                tercile[5][1] = [0, 0, 0]
    path = tmp_path / "input.json"
    path.write_text(json.dumps(data))
    dest = tmp_path / "report.json"
    with np.errstate(all="ignore"):
        q.cmd_pooled(SimpleNamespace(sums=path, out=dest, seed=42, boot=999, coverage=None))
    rows = json.loads(dest.read_text())["per_day"]
    assert rows["SOL"][day] is None and rows["BTC"][day] is not None
    assert "| SOL | n/a |" in capsys.readouterr().out
