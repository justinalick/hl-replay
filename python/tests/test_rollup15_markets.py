"""Same-clock returns from multiple markets should not depend on market order."""
from itertools import permutations

from hyperghost import backtest, kit


def test_simultaneous_markets_keep_offsetting_returns(monkeypatch):
    monkeypatch.setattr(kit, "_bounds", lambda w: (w["market"], w["i"], w["i"] + 1))
    monkeypatch.setattr(kit, "_resolved", lambda w, role: {"role": role})
    pnl = {"BTC": 1e16, "ETH": 1., "SOL": -1e16}

    def run(jobs, *args):
        return [{"market": j["window"]["market"], "params": j["params"], "fills": 1,
                 "unpaid_funding_hours": 0,
                 "_buckets": {0: pnl[j["window"]["market"]] if j["params"]["v"] else 0.}}
                for j in jobs]

    monkeypatch.setattr(kit, "_map", run)
    for order in permutations(pnl):
        steps = [[{"i": i, "market": coin} for coin in order] for i in range(2)]
        result = backtest.walk_forward({"strategy": "x", "grid": {"v": [0, 1]}, "steps": steps},
                                       workers=1)
        fold, = result["folds"]
        assert fold["chosen"] == {"v": 1}
        assert fold["train"]["net"] == fold["test"]["net"] == result["test"]["net"] == 1.


def test_overlapping_windows_do_not_mutate_the_source_buckets():
    rows = [{"_buckets": {0: 1., 1: 2.}}, {"_buckets": {1: 3., 2: 4.}}]
    assert backtest._together(rows) == {0: 1., 1: 5., 2: 4.}
    assert backtest._together(rows[:1]) == {0: 1., 1: 2.}
    assert rows[0]["_buckets"][1] == 2.
