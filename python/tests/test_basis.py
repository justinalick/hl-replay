from dataclasses import replace
from datetime import date, datetime, timedelta, timezone
from fractions import Fraction

import pytest
from hyperghost.basis import Book, Price, linked_change, monitor, weights

t = datetime(2026, 3, 9, 14, tzinfo=timezone.utc)  # noqa: UP017
session = ((t - timedelta(hours=1), t + timedelta(hours=1)),)
perp = Book(
    ((103, 10),), ((104, 2), (105, 10)), t, 1, "USD", session, per_contract="0.1"
)
a = Book(((98, 4),), ((100, 4),), t, 2, "USD", session)
b = replace(a, bids=((100, 2),), asks=((102, 2),))
mix = {"H": Fraction(1, 2), "M": Fraction(1, 2)}


DEFAULT_ORACLE = Price(101, t)


def quote(legs, oracle=DEFAULT_ORACLE, now=t, fx=None):
    return monitor(
        now,
        timedelta(seconds=30),
        perp,
        Price(102, t),
        oracle,
        mix,
        legs,
        fx or {},
        [3, 4, 12],
    )


def test_two_directions_limits_and_fee_net():
    r = quote({"H": a, "M": b})
    assert (r["fair"], r["mark_basis"], r["oracle_basis"]) == (100, 2, 1)
    small, buy, big, _, sell, _ = r["rows"]
    assert small["size"] == 0 and small["reasons"] == ("rounding",)
    assert buy["edge"] == Fraction("-22.4")
    assert sell["edge"] == Fraction("7.6") and sell["contracts"] == {"H": 1, "M": 1}
    assert big["size"] == 8 and big["residual"] == 4 and "depth" in big["reasons"]


def test_missing_and_stale_inputs_and_fx():
    missing = quote({"H": a})
    assert missing["fair"] is None and missing["rows"][1]["edge"] is None
    stale = quote({"H": a, "M": b}, Price(10, t - timedelta(seconds=31)))
    assert stale["fair"] == 100 and stale["rows"][1]["size"] == 0
    eur = replace(a, currency="EUR")
    assert quote({"H": eur, "M": b})["fair"] is None
    assert quote({"H": eur, "M": b}, fx={"EUR": Price(2, t)})["fair"] == Fraction(
        "149.5"
    )
    assert not quote({"H": replace(a, received=t + timedelta(seconds=1)), "M": b})[
        "rows"
    ][1]["size"]


def test_holiday_and_dst():
    holiday = quote({"H": replace(a, sessions=()), "M": b})
    assert holiday["fair"] == 100 and all(row["size"] == 0 for row in holiday["rows"])
    # New York's offsets either side of the change on March 8, written out
    # because Windows has no time zone database.
    ny = {d: timezone(timedelta(hours=h)) for d, h in ((6, -5), (9, -4))}
    regular = replace(
        a,
        sessions=tuple(
            (
                datetime(2026, 3, d, 9, 30, tzinfo=ny[d]),
                datetime(2026, 3, d, 16, tzinfo=ny[d]),
            )
            for d in (6, 9)
        ),
    )
    assert regular.is_open(t) and not regular.is_open(t.replace(day=6))
    assert not regular.is_open(t.replace(hour=20))
    with pytest.raises(ValueError):
        regular.is_open(t.replace(tzinfo=None))


def test_roll_chain_uses_previous_basket():
    curve = {"H": date(2026, 3, 20), "M": date(2026, 6, 19), "U": date(2026, 9, 18)}
    assert weights(curve, curve["M"]) == {"M": 1}
    assert weights(curve, date(2026, 6, 20))["U"] == Fraction(1, 91)
    prices = {"H": 99, "M": 101, "U": 103}
    assert linked_change(mix, prices, prices) == 0
    assert linked_change(mix, prices, {"M": 101, "U": 103}) is None
    with pytest.raises(ValueError):
        weights(curve, date(2027, 1, 1))


def test_reject_target_before_first_expiry():
    with pytest.raises(ValueError):
        weights({"A": date(2026, 3, 1), "B": date(2026, 4, 1)}, date(2026, 2, 1))


def test_a_missing_perp_book_says_so():
    with pytest.raises(ValueError, match="perp's Book"):
        monitor(t, timedelta(seconds=30), None, None, None, mix, {}, {}, [4])


def test_reused_ladder_and_session_buffers_cannot_reprice_an_earlier_basis():
    bids, asks = [[98, 4]], [[100, 4]]
    hours = [list(session[0])]
    captured = replace(a, bids=bids, asks=asks, sessions=hours)
    expected = quote({"H": a, "M": b})

    # A later update overwrites the adapter's arrays. It must never reach
    # the earlier as-of computation with that computation's receipt time.
    bids[0][:] = [120, 20]
    asks[0][:] = [122, 20]
    assert quote({"H": captured, "M": b}) == expected
    hours[0][1] = t
    assert quote({"H": captured, "M": b}) == expected


def test_basis_materializes_single_pass_ladders_and_trading_sessions():
    captured = replace(a, bids=iter(a.bids), asks=iter(a.asks), sessions=iter(session))
    for _ in range(2):
        assert quote({"H": captured, "M": b}) == quote({"H": a, "M": b})
