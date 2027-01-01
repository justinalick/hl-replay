import pytest
from types import SimpleNamespace as NS
from hyperghost.portfolio_stress import Shock, stress
from hyperghost.portfolio_margin import Margin


def test_one_offline_symbol_is_one_market():
    assert Shock(offline="BTC").offline == ("BTC",)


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


def test_offline_markets_stay_offline_across_repeated_stress_runs():
    margin = Margin({"c": 100}, {"X": "c"}, {"X": [(0, 2)]}, {"X": 100})
    desk = NS(
        positions={"X": 4},
        ts_ns=1,
        open={},
        stopped=False,
        depth=lambda m, n: ([(99, 4)], []),
    )
    shock = Shock(offline=iter(["X"]))
    for _ in range(2):
        assert stress(desk, margin, shock)["exits"]["X"] == {
            "cost": 0, "remaining": 4, "exited": 0
        }


def test_stress_waits_for_matching_and_all_accounting_hooks():
    import hyperghost as hg
    from hyperghost.portfolio import Portfolio

    account = Margin({"c": 10**10}, {"BTC": "c"}, {"BTC": [(0, 10)]}, {"BTC": 1000000})
    observed = []

    class Observe:
        def check(self, p, phase):
            try:
                equity = stress(p, account, Shock())["pools"]["c"]["reporting_equity"]
            except ValueError as exc:
                assert "completed cut" in str(exc)
                equity = None
            observed.append((phase, equity))

        def before_match(self, p):
            self.check(p, "matching")

        def on_block(self, p):
            self.check(p, "accounting")

        def on_clock(self, p):
            self.check(p, "decision")

    replay = hg.OxfordReplay(*hg.fixture_paths())
    desk = Portfolio([replay], hooks=[Observe(), account])
    assert desk.step()
    ask = desk.depth("BTC")[1][0][0]
    desk.submit("BTC", "bid", (ask // 10 + 100) * 10, 100, "ioc")
    assert desk.step() and desk.positions["BTC"] == 100
    final = account.health(desk, "c").equity
    assert observed[-3:] == [("matching", None), ("accounting", None), ("decision", final)]
    assert stress(desk, account, Shock())["pools"]["c"]["reporting_equity"] == final


def test_reusing_scenario_buffers_does_not_change_an_earlier_shock():
    margin = Margin({"c": 100}, {"X": "c"}, {"X": [(0, 2)]}, {"X": 100})
    desk = NS(positions={"X": 4}, ts_ns=1, open={}, stopped=False,
              depth=lambda m, n: ([(99, 4)], []))
    moves, funding = {"X": -1000}, {"X": 100}
    collateral, depth = {"c": 9000}, {"X": 5000}
    shock = Shock(moves, funding, collateral, depth)
    expected = stress(desk, margin, shock)
    for buffer in (moves, funding, collateral, depth):
        buffer.clear()
    assert stress(desk, margin, shock) == expected
