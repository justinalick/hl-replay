"""Fixtures may include other perps alongside the three named markets."""
import gzip
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import fidelity_node as node
import fidelity_node_days as days


def test_extra_market_keeps_own_row_only(tmp_path, monkeypatch):
    with gzip.open(ROOT / "study/fidelity-node/node_sums_utc.json.gz", "rt") as f:
        sums = json.load(f)
    a, b = sums["windows"][:2]
    b.update(coin="DOGE", label="DOGE_20261216_b")
    sums["windows"] = [a, b]
    path = tmp_path / "two.gz"
    with gzip.open(path, "wt") as f:
        json.dump(sums, f)
    monkeypatch.setattr(days, "REPS", 100)
    daily, _ = days.report([path])
    g = daily["groups"]
    day = "20261216"
    assert g["DOGE"][day]["real_usd"] > 0
    assert g["BTC+ETH+SOL"][day] == g["BTC"][day]
    assert daily["maker_share"]["BTC+ETH+SOL"][day]["maker_traded_usd"] == a["maker_traded_usd"]
    dest = tmp_path / "report.json"
    node.report(path, dest)
    r = json.loads(dest.read_text())
    assert r["pooled"]["perps"] == r["by_coin"]["BTC"]
    assert r["maker_traded_share"]["eligible_traded_usd"] == a["eligible_traded_usd"] / a["maker_traded_usd"]
