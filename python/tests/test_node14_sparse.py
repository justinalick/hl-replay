"""No fills or no independent buckets mean unavailable uncertainty."""
import gzip
import json
import math
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import fidelity_node as node
import fidelity_node_days as days


@pytest.mark.parametrize("draw", [node.boot, node.clock_boot])
def test_no_positive_denominators(draw):
    cells = [dict(cluster=("btc", i), bucket=i, real=0, twin=1) for i in range(2)]
    assert all(math.isnan(x) for x in draw(cells, "twin", "real", reps=100))


def test_no_maker_volume_or_trades(tmp_path, capsys):
    with gzip.open(ROOT / "study/fidelity-node/node_sums_utc.json.gz", "rt") as f:
        sums = json.load(f)
    w = sums["windows"][0]
    sums["windows"] = [w]
    w["maker_traded_usd"] = 0
    w["cells"] = [[i, "alo", "live", "0"] + [0] * len(node.SUM_KEYS) for i in (5991492, 5991493)]
    path = tmp_path / "zero.gz"
    with gzip.open(path, "wt") as f:
        json.dump(sums, f)
    dest = tmp_path / "result.json"
    node.report(path, dest)
    r = json.loads(dest.read_text())
    assert r["by_coin"]["BTC"]["recall_ci"] == [None, None]
    assert r["maker_traded_share"]["eligible_traded_usd"] is None
    assert "nan" not in capsys.readouterr().out.lower()


def test_day_report_matches_single_bucket_rule(monkeypatch):
    monkeypatch.setattr(days, "REPS", 100)
    c = dict.fromkeys(node.SUM_KEYS, 0)
    c.update(day="20261216", clock=1, bucket=1, real=4, twin=2)
    result = days.clean(days.summary([c]))
    assert result["recall"] == 0.5
    assert result["recall_ci"] == [None, None]
    assert days.summary([c, dict(c, clock=2)])["recall_ci"] == [0.5, 0.5]
