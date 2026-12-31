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


def test_competition_propagates_configuration_errors_but_records_refusals():
    from hyperghost.portfolio_margin import Margin

    def play(market):
        margin = Margin({"a": 0}, {market: "a"}, {market: [(0, 10)]}, {market: 900000})
        p = Portfolio([hg.OxfordReplay(*hg.fixture_paths()), hg.NodeReplay(**hg.node_fixture_paths())], hooks=[margin])
        assert p.step()
        c = Competition({"a": lambda v: [Quote("BTC", "bid", 800000, 100)]})
        c(p)
        return c.results[0][-1]

    with pytest.raises(ValueError, match="unmapped perp"):
        play("SOL")
    assert play("BTC") == "insufficient free margin"


def test_a_copy_goes_on_with_a_fork():
    from copy import deepcopy

    d = Portfolio([hg.OxfordReplay(*hg.fixture_paths())])
    d.step()
    c = Competition({"a": lambda v: [] if v.orders else [Quote("BTC", "bid", 500000, 100)], "b": lambda v: []})
    c(d)
    fork, twin = d.fork(), deepcopy(c)
    for _ in range(3):
        for desk, game in ((d, c), (fork, twin)):
            desk.step()
            game(desk)
    assert twin.results == c.results and len(c.results) == 1
    assert twin.positions == c.positions and fork.states == d.states
    with pytest.raises(ValueError, match="another portfolio"):
        twin(d)
