import pytest
import hyperghost as hg
from hyperghost.portfolio import Portfolio
from hyperghost.competition import Competition, Quote, Cancel


def test_shared_taker_depth_and_no_peer_order_leak():
    d = Portfolio([hg.OxfordReplay(*hg.fixture_paths())])
    d.step()
    price = d.depth("BTC")[1][0][0]

    def trade(view):
        assert not view.orders
        return [Quote("BTC", "bid", price, 10**9, "ioc")]

    c = Competition({"a": trade, "b": trade})
    c(d)
    d.step()
    assert d.new_fills and {d.orders[f.key].owner for f in d.new_fills} == {"a"}
    c(d)
    assert [x[1] for x in c.results] == ["a", "b", "b", "a"]
    assert c.positions["a"]["BTC"] == d.positions["BTC"]


def test_cannot_cancel_foreign_order():
    d = Portfolio([hg.OxfordReplay(*hg.fixture_paths())])
    d.step()
    k = d.submit("BTC", "bid", 500000, 100, owner="a")
    with pytest.raises(ValueError, match="foreign"):
        Competition({"b": lambda v: [Cancel(k)]})(d)
