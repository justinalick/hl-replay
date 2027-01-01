"""A fractional forward horizon must not round at contemporary epoch times."""

from contextlib import closing
from fractions import Fraction

import pytest

from hl_market.scanner import markout
from hl_market.store import append, open_db


@pytest.mark.parametrize("horizon", [1.0, 0.25, 0.000000249, Fraction(1, 4)])
def test_forward_fractional_seconds(tmp_path, horizon):
    start = 1800000000000000001
    target = start + round(horizon * 1000000000)
    alert = dict(coin="SOL", clock="exchange", time_ns=str(start),
                 seq=0, recv=0, values={"mid": 100})
    with closing(open_db(tmp_path / "tape", True)) as db:
        for ns, price in [(target - 1, 90), (target, 101)]:
            append(db, [("SOL", "book", 1, ns // 1000000,
                         dict(ns=str(ns), bids=[[price - 1, 1]], asks=[[price + 1, 1]]))])
        assert markout(db, alert, horizon) == pytest.approx(100)


def test_subnanosecond_horizon_has_no_extra_grace(tmp_path):
    start = 1800000000000000001
    ns = start + 5000000001
    alert = dict(coin="SOL", clock="exchange", time_ns=str(start),
                 seq=0, recv=0, values={"mid": 100})
    with closing(open_db(tmp_path / "tape", True)) as db:
        append(db, [("SOL", "book", 1, ns // 1000000,
                     dict(ns=str(ns), bids=[[99, 1]], asks=[[101, 1]]))])
        assert markout(db, alert, 0.0000000001) is None
