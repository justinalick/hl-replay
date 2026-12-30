import pytest
from types import SimpleNamespace as NS
from hyperghost.portfolio_stress import Shock, stress
from hyperghost.portfolio_margin import Margin


def test_joint_scenario_leaves_actual_account_intact():
    a = Margin(
        {"pool": 200},
        {"X": "pool", "Y": "pool"},
        {m: [(0, 10)] for m in "XY"},
        {"X": 100, "Y": 100},
    )
    d = NS(
        positions={"X": 10, "Y": -10},
        ts_ns=5,
        open={},
        stopped=False,
        depth=lambda m, n: ([(90, 8)], [(110, 4)]),
    )
    x = stress(
        d,
        a,
        Shock({"X": -1000, "Y": 1000}, {"X": 100}, {"pool": 9000}, {"X": 5000}, ("Y",)),
    )
    assert x["pools"]["pool"]["breach"]
    assert x["pools"]["pool"]["reporting_equity"] * 10 == -81
    assert x["exits"] == {
        "X": {"exited": 4, "remaining": 6, "cost": 36},
        "Y": {"exited": 0, "remaining": 10, "cost": 0},
    }
    assert a.cash["pool"] == 200 and a.marks["X"] == 100
    with pytest.raises(ValueError):
        stress(d, a, Shock(depth={"X": 10001}))
