"""Faster per-stratum scoring must preserve every bucket and the returned trace."""
import pytest
import hyperghost as hg
from hyperghost.selection import _score, audit


@pytest.fixture(scope="module")
def btc():
    return hg.OxfordReplay(*hg.fixture_paths())


@pytest.mark.parametrize("model,clock,allocation", [
    ("exact", "asof", "fifo"), ("predicted", "after", "proportional"),
])
def test_breakdown_matches_independent_filter(btc, model, clock, allocation):
    report = audit(btc, count=1500, seed=42, model=model, clock=clock, allocation=allocation,
                   include_trace=True, breakdown_ms=500, horizons=[50, 500], fee_bps=-0.2)
    data = report["trace"]
    assert len(report["strata"]) > 1
    assert sum(x["sampled"] for x in report["strata"].values()) == len(data["orders"])
    for key, row in report["strata"].items():
        side, tif, position = key.split("/")
        orders = [o for o in data["orders"] if o["tif"] == tif
                  and (o["sign"] == 1) == (side == "bid")
                  and (o["ahead"] == 0) == (position == "front")]
        assert row["score"] == _score(dict(data, orders=orders), 500, allocation, clock, model, -0.2)
    assert report["horizons_ms"]["500"] == _score(data, 500, allocation, clock, model, -0.2)


def test_bad_totals_fail_even_when_scoring_exact_only(btc, monkeypatch):
    import json
    from types import SimpleNamespace

    data = audit(btc, count=15, include_trace=True)["trace"]
    order = next(o for o in data["orders"] if not o["excluded"])
    order["predicted"] += 1
    monkeypatch.setattr(btc, "_session", SimpleNamespace(holdout_json=lambda *args: json.dumps(data)))
    with pytest.raises(ValueError, match="print totals"):
        audit(btc, count=15, model="exact", breakdown_ms=100)
