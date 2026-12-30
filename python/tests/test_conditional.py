from types import SimpleNamespace as NS
from hyperghost.conditional import Trigger, Triggers
from hyperghost.reference_tape import Update, ReferenceTape
from hyperghost.portfolio import Key


def test_first_cross_inside_block_wins_even_if_mark_rebounds():
    t = ReferenceTape([Update(3, 2, "A", "mark", 90), Update(4, 4, "A", "mark", 111)])
    s = Triggers(t, 10)
    d = NS(
        observed={"A": 1}, ts_ns=1, decimals=lambda m: (4, 2), submit=lambda *a, **kw: a
    )
    s.arm(d, Trigger("A", "ask", "stop", 90, 5, group="b"))
    s.arm(d, Trigger("A", "ask", "take", 110, 5, 111, "b"))
    d.ts_ns = 4
    t.advance(4)
    s.on_clock(d)
    assert s.results == {1: ("A", "ask", 81, 5, "ioc"), 2: "canceled"}


def test_canceled_parent_and_stale_input():
    k = Key("A", 1)
    d = NS(observed={"A": 1}, ts_ns=1, orders={k: 1}, states={k: NS(status="canceled")})
    t = ReferenceTape([Update(10, 2, "A", "mark", 120)])
    s = Triggers(t, 1)
    s.arm(d, Trigger("A", "bid", "stop", 105, 1, parent=k))
    s.arm(d, Trigger("A", "bid", "stop", 105, 1))
    d.ts_ns = 10
    t.advance(10)
    s.on_clock(d)
    assert s.results == {1: "canceled"} and 2 in s.waiting
