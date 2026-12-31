import pytest
import hyperghost as hg
from hyperghost.portfolio import Portfolio, Refused
from hyperghost.portfolio_margin import Margin


def test_order_during_fill_accounting_cannot_reuse_spent_cash():
    class Replenish:
        def on_block(self, desk):
            if desk.new_fills:
                with pytest.raises(Refused):
                    desk.submit("BTC", "bid", price, 100)

    marks = {}
    ledger = Margin({"pool": 0}, {"BTC": "pool"}, {"BTC": [(0, 1)]}, marks)
    p = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[Replenish(), ledger])
    assert p.step()
    price = marks["BTC"] = p.depth("BTC")[1][0][0] + 1000
    ledger.post("BTC", price * 100)
    p.submit("BTC", "bid", price, 100, "ioc")
    assert p.step() and p.positions["BTC"] == 100
    assert ledger.health(p, "pool").free >= 0
    p.submit("BTC", "ask", price, 100)
