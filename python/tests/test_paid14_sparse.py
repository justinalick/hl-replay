"""A paid-order report may have no placement or queue comparisons."""
import gzip
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import fidelity_paid as paid


def test_no_jumps_or_paid_comparisons(tmp_path, capsys):
    with gzip.open(ROOT / "study/fidelity-paid/paid_sums_utc.json.gz", "rt") as f:
        s = json.load(f)
    w = s["windows"][0]
    for key in w["placements"]:
        w["placements"][key] = 0
    s["windows"] = [w]
    s["buckets"] = []
    s["tables"] = {k: [] for k in paid.TABLES}
    path = tmp_path / "empty.gz"
    with gzip.open(path, "wt") as f:
        json.dump(s, f)
    dest = tmp_path / "report.json"
    paid.report(path, dest)
    res = json.loads(dest.read_text())
    assert res["placements"][w["coin"]]["jumped"] == 0
    assert res["groups"]["all_paid"]["queue_ratio"] is None
    assert "nan" not in capsys.readouterr().out.lower()
