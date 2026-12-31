import pytest
import hyperghost as hg
from hyperghost.portfolio import Portfolio, Refused
from hyperghost.portfolio_margin import Margin


def test_nested_submit_cannot_spend_the_outer_reservation():
    class Hedge:
        def before_submit(self, desk, request):
            if request.owner == "outer":
                desk.submit("BTC", "bid", 900000, 100, owner="nested")

    ledger = Margin({"pool": 90000000}, {"BTC": "pool"}, {"BTC": [(0, 1)]}, {"BTC": 900000})
    p = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[ledger, Hedge()])
    assert p.step()
    with pytest.raises(Refused):
        p.submit("BTC", "bid", 900000, 100, owner="outer")
    assert not p.open
    p.submit("BTC", "bid", 900000, 100)
    assert ledger.health(p, "pool").free == 0
