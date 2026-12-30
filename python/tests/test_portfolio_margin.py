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
