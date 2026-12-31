from types import SimpleNamespace as NS
import pytest
from hyperghost.lifecycle import Change, Lifecycle


def test_no_post_halt_orders_and_once_only_settlement():
    called = []
    p = NS(ts_ns=1, settled_markets=set(), positions={"A": -3}, withdraw_all=called.append)
    s = Lifecycle(
        [
            Change(2, "A", "halt"),
            Change(3, "A", "open"),
            Change(3, "A", "rules", step=2),
            Change(4, "A", "delist"),
            Change(5, "A", "settle", 101),
        ]
    )
    r = NS(market="A", lots=1, price=10)
    s.before_match(p)
    s.before_submit(p, r)
    for t in (2, 3, 4, 5, 5):
        p.ts_ns = t
        s.before_match(p)
        with pytest.raises(ValueError):
            s.before_submit(p, r)
    assert (
        called == ["A"] * 4 and s.settled["A"] == (5, -3, -303) and not p.positions["A"]
    )
    with pytest.raises(ValueError):
        Lifecycle([Change(1, "A", "settle", 1), Change(2, "A", "open")])
