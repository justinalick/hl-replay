from types import SimpleNamespace

from hyperghost.portfolio_margin import Margin
from hyperghost.portfolio_stress import Shock, stress


def test_stress_prices_all_markets_before_freezing_pool_balances():
    pending = {"Y": -1}
    calls = []

    def price(market, ts):
        calls.append((market, ts))
        if market in pending:
            # The last mark arrives with a payment for the first pool.
            margin.post("X", pending.pop(market))
        return 100

    margin = Margin({"a": 0, "b": 1000}, {"X": "a", "Y": "b"},
                    {m: [(0, 10)] for m in "XY"}, price)
    margin.post("X", -950)
    desk = SimpleNamespace(positions={"X": 10, "Y": 1}, ts_ns=1, stopped=False, open={},
                           depth=lambda m, n: ([], []))
    plain = stress(desk, margin, Shock())
    assert calls == [("X", 1), ("Y", 1)]
    assert plain["pools"]["a"]["breach"]
    assert plain["pools"]["a"]["health"] == margin.health(desk, "a")
    stressed = stress(desk, margin, Shock(funding={"X": 100}))
    assert stressed["pools"]["a"]["health"].equity == 39
    assert margin.cash == {"a": -951, "b": 1000}
