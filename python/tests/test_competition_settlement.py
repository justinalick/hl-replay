import hyperghost as hg
from hyperghost.competition import Competition, Quote
from hyperghost.lifecycle import Change, Lifecycle
from hyperghost.portfolio import Portfolio


def test_settlement_clears_offsetting_participant_positions():
    tape = hg.OxfordReplay(*hg.fixture_paths())
    times = next(tape.blocks())["ts_ns"].unique().sort()
    p = Portfolio([tape], hooks=[Lifecycle([Change(times[2], "BTC", "settle", 500000)])])
    views = {}

    def strategy(name, side, price):
        def act(view):
            views[name] = dict(view.positions)
            return [Quote("BTC", side, price, 100, "ioc")] if view.ts_ns == times[0] else []
        return act

    c = Competition({"a": strategy("a", "bid", 2000000), "b": strategy("b", "ask", 500000)})
    assert p.step()
    c(p)
    assert p.step()
    c(p)
    assert views == {"a": {"BTC": 100}, "b": {"BTC": -100}}
    assert p.step()
    c(p)
    assert views == {"a": {"BTC": 0}, "b": {"BTC": 0}}
