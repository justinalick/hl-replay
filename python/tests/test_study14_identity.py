"""A renamed coin-hour cannot provide observations for another cluster."""
import json
from pathlib import Path
import sys
from types import SimpleNamespace

import pytest

pytest.importorskip("numpy")
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import latency
import m9_pooled
import priority_rules
import toxicity


@pytest.mark.parametrize("module", [m9_pooled, latency, priority_rules, toxicity])
@pytest.mark.parametrize("wrong", ["label", "coin", "horizons_ns"])
def test_misfiled_hour(tmp_path, monkeypatch, module, wrong):
    if module is latency and wrong != "label":
        pytest.skip("latency records only a label")
    name = "BTC_20251202_00"
    sums = {"coin": "BTC", "label": name, "horizons_ns": [0, 10**9, 10**10, 6 * 10**10]}
    sums[wrong] = {"coin": "ETH", "label": "BTC_20251202_01", "horizons_ns": [0, 1, 10, 60]}[wrong]
    (tmp_path / (name + ".json")).write_text(json.dumps(sums))
    hours = tmp_path / "hours.tsv"
    hours.write_text("coin\tdate\thour\tstatus\nBTC\t20251202\t0\tok\n")
    with pytest.raises(SystemExit, match=name):
        if module is m9_pooled:
            monkeypatch.setattr(sys, "argv", ["m9_pooled.py", str(tmp_path)])
            module.main()
        else:
            module.load(SimpleNamespace(dir=tmp_path, hours=hours))
