from fractions import Fraction

import hyperghost as hg
import pytest

from hyperghost.portfolio import Portfolio
from hyperghost.portfolio_margin import Margin
from hyperghost.portfolio_stress import Shock, stress


@pytest.mark.parametrize("source", ["marks", "instance", "subclass", "class"])
def test_shock_uses_one_price_read_for_funding_and_pool_health(source, monkeypatch):
    reads = []

    def mark(market, timestamp):
        reads.append((market, timestamp))
        return 900_003

    class CustomMargin(Margin):
        def price(self, m, t):
            return mark(m, t)

    if source == "class":
        monkeypatch.setattr(Margin, "price", CustomMargin.price)
    cls = CustomMargin if source == "subclass" else Margin
    account = cls({"c": 30_000_000}, {"BTC": "c"}, {"BTC": [(0, 10)]}, mark)
    if source == "instance":
        account.price = mark
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[account])
    assert desk.step()
    desk.submit("BTC", "bid", 950_000, 101, "ioc")
    assert desk.step() and desk.positions["BTC"] == 101
    cash = account.cash["c"]
    reads.clear()

    result = stress(desk, account, Shock(moves={"BTC": -5000}, funding={"BTC": 1}))
    assert result["marks"] == {"BTC": 450_001}
    notional = 101 * 450_001
    pool = result["pools"]["c"]
    assert pool["health"] == (
        cash + notional - Fraction(notional, 10_000), Fraction(notional, 10), Fraction(notional, 20)
    )
    assert pool["breach"]
    assert reads == [("BTC", desk.ts_ns)]
    assert account.cash["c"] == cash
    assert account.price("BTC", desk.ts_ns) == 900_003
