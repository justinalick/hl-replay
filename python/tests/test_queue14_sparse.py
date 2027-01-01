"""A missing coin-day or empty dollar band must not drop other estimates."""
import json
from pathlib import Path
import sys
from types import SimpleNamespace

import pytest

np = pytest.importorskip("numpy")
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import queue_value


def test_sparse_dollar_bands_and_days(tmp_path, capsys):
    data = json.loads((ROOT / "study/m14/sums.json").read_text())
    first = min(k.split("_")[1] for k in data["hours"])
    for key in list(data["hours"]):
        if key.startswith("ETH_" + first):
            del data["hours"][key]
            continue
        for c in data["hours"][key]["dollars"][0][0]:
            c[:] = [0, 0, 0]
    path = tmp_path / "sums.json"
    path.write_text(json.dumps(data))
    dest = tmp_path / "results.json"
    with np.errstate(all="ignore"):
        queue_value.cmd_pooled(SimpleNamespace(sums=path, out=dest, seed=42, boot=999, coverage=None))
    r = json.loads(dest.read_text())
    c, control = r["by_dollars_ahead"]["BTC"]["1 s"][:2]
    assert c["value_bps"] is c["p_fill"] is None
    assert c["twins"] > 0 and control["p_fill"] is not None
    assert first not in r["per_day"]["ETH"] and first in r["per_day"]["BTC"]
    assert "| ETH | n/a |" in capsys.readouterr().out
