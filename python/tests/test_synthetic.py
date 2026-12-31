from datetime import date

import pytest
from hyperghost.synthetic import Definition, Quote, replay, roll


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


def test_scheduled_rebalance_preserves_intervening_quotes():
    events = [
        Definition(1, 1, (("A", 1),)),
        Definition(2, 10, (("A", 2),)),
        Quote(3, "A", 10, 11, 6, 6),
        Quote(8, "A", 12, 13, 6, 6),
        Quote(11, "A", 14, 15, 6, 6),
    ]
    assert [(b.ts_ns, b.bid) for b in replay(events, 5)] == [
        (1, None),
        (3, 10),
        (8, 12),
        (10, 24),
        (11, 28),
    ]


def test_scheduled_definition_snapshots_each_leg_on_receipt():
    row = ["H", 1]

    def stream():
        yield Quote(1, "H", 100, 101, 8, 10)
        yield Definition(2, 5, (row,))
        # The adapter reuses its row while preparing a later update.
        row[:] = ["M", -2]
        yield Quote(6, "M", 45, 46, 5, 9)
        yield Definition(7, 7, (row,))

    assert [(b.ts_ns, b.bid, b.ask) for b in replay(stream(), 10)] == [
        (5, 100, 101),
        (6, 100, 101),
        (7, -92, -90),
    ]
