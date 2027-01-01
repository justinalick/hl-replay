"""Routing stops when filled but must cross an unaffordable lot."""
from hyperghost.depth_hedge import Depth, Venue, route


def test_lot_remainder_and_fee_ties_on_both_sides():
    venues = {v: Venue(lot, 0, 1, 0, 10) for v, lot in [("Z", 1), ("B", 4), ("A", 3)]}
    ticks = {v: Depth({99: 1, 98: 5}, {100: 1, 101: 5}).events(v, 1, 2)[1] for v in venues}
    for sign in (1, -1):
        orders, left = route("q", 3, sign * 4, 100 if sign > 0 else 99, 100, venues, ticks)
        assert not left
        assert [(o.venue, o.data.units) for o in orders] == [("A", 3 * sign), ("Z", sign)]
    orders, left = route("r", 3, 50, 101, 100, venues, ticks)
    assert left == 2
    assert sum(o.data.units for o in orders) == 48
