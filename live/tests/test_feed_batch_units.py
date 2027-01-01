"""Reusing wire amounts must not conflate precision or change event order."""

import pytest

from hg_live import feed
from test_feed import acct, fill, m


def normalize(rows):
    data = dict(user=acct, fills=rows)
    return list(feed.normalize(dict(channel="userFills", data=data), acct, m))


def test_repeated_amounts_are_scoped_to_one_frame_and_scale(monkeypatch):
    rows = [
        dict(fill, tid=i, side="A" if i % 2 else "B", sz="1", px="1", fee="1", closedPnl="1")
        for i in range(32)
    ]
    singles = [normalize([row])[0] for row in rows]
    calls = []
    original = feed.units

    def observe(value, places):
        calls.append((value, places))
        return original(value, places)

    monkeypatch.setattr(feed, "units", observe)
    for _ in range(2):
        calls.clear()
        assert normalize(rows) == singles
        assert sorted(calls) == [("1", 2), ("1", 4), ("1", 8)]


@pytest.mark.parametrize("value", [True, {}, "1.001"])
def test_repeated_amounts_do_not_bypass_lot_validation(value):
    rows = [dict(fill, sz="1")] * 10 + [dict(fill, sz=value)]
    with pytest.raises(ValueError):
        normalize(rows)
