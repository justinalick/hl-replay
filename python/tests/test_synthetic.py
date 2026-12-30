from datetime import date
from hyperghost.synthetic import replay, Definition, Quote, roll
import pytest


def test_spread_and_missing_leg():
    data = [
        Definition(0, 0, (("H", 1), ("M", -2))),
        Quote(1, "H", 100, 101, 8, 10),
        Quote(2, "M", 45, 46, 5, 9),
        Quote(4, "M", 46, 47, 10, 10),
    ]
    r = list(replay(data, 1))
    assert r[1].missing == ("M",) and r[-1].missing == ("H",)
    assert (r[2].bid, r[2].ask, r[2].bid_capacity, r[2].ask_capacity) == (8, 11, 4, 2)
    with pytest.raises(ValueError):
        list(replay(data[::-1], 3))


def test_rebalance_first_known_cut():
    dates = {"A": date(2026, 1, 1), "B": date(2026, 1, 3)}
    d = roll(5, 2, dates, date(2026, 1, 2))
    x = list(replay([Quote(1, "A", 10, 11, 1, 2), Quote(3, "B", 20, 21, 3, 2), d], 5))
    assert len(x) == 1 and x[0].ts_ns == 5 and x[0].ask == 16
