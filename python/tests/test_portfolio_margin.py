from types import SimpleNamespace as NS
import pytest
from hyperghost.portfolio import Key, Request
from hyperghost.portfolio_margin import Margin, requirements


def test_tier_continuity_and_pool_reservations():
    assert requirements(200, ((0, 10), (100, 5))) == (40, 15)
    s = Margin(
        {"cross": 10, "iso": 20},
        {"A": "cross", "B": "cross", "C": "iso"},
        {m: ((0, 10),) for m in "ABC"},
        dict.fromkeys("ABC", 10),
    )
    d = NS(
        positions=dict.fromkeys("ABC", 0),
        ts_ns=1,
        open={},
        states={},
        decimals=lambda m: (4, 2),
    )
    a = Request("A", "bid", 10, 10, "alo", "one")
    s.before_submit(d, a)
    k = Key("A", 0)
    d.open[k] = a
    d.states[k] = NS(filled=4)
    d.positions["A"] = 4
    d.new_fills = [NS(key=k, signed=4, price=10)]
    s.on_block(d)
    assert s.health(d, "cross").free == 0
    with pytest.raises(ValueError):
        s.before_submit(d, a._replace(market="B"))
    s.before_submit(d, a._replace(market="C"))
    s.post("A", -100)
    s.before_submit(d, a._replace(side="ask", lots=4))
    with pytest.raises(ValueError):
        s.before_submit(d, a._replace(side="ask", lots=5))


def test_invalid_floor_and_missing_mark():
    with pytest.raises(ValueError):
        Margin({"x": 1}, {"A": "x"}, {"A": [(10, 2)]}, {})
    s = Margin({"x": 1}, {"A": "x"}, {"A": [(0, 2)]}, {})
    with pytest.raises(ValueError):
        s.price("A", 1)


@pytest.mark.parametrize("first", ["bid", "ask"])
def test_opposing_iocs_can_both_execute(first):
    margin = Margin({"pool": 10_500_000}, {"X": "pool"}, {"X": [(0, 20)]}, {"X": 955000})
    d = NS(positions={"X": 0}, open={}, states={}, ts_ns=1, decimals=lambda m: (4, 2))
    bid = Request("X", "bid", 1010000, 100, "ioc", "a")
    ask = Request("X", "ask", 900000, 100, "ioc", "b")
    a, b = (bid, ask) if first == "bid" else (ask, bid)
    margin.before_submit(d, a)
    k = Key("X", 1)
    d.open[k] = a
    d.states[k] = NS(filled=0)
    with pytest.raises(ValueError, match="insufficient free margin"):
        margin.before_submit(d, b)
    margin.post("X", 6_000_000)
    margin.before_submit(d, b)
