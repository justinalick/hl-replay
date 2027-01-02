import pytest

from hyperghost.depth_hedge import Depth, Exchange, Venue, route


@pytest.mark.parametrize("sign", [-1, 1])
@pytest.mark.parametrize("reserve", [False, True])
def test_reserving_on_received_tick_cannot_remove_private_depth(sign, reserve):
    venues = {"X": Venue(1, 0, 1, 1, 10)}
    book = Depth({99: 3}, {100: 3}, complete=False)
    private, tick = book.events("X", 1, 2)
    engine = Exchange(venues)
    engine(private)
    px = 99 if sign < 0 else 100
    orders, left = route("a", 2, sign * 2, px, px, venues, {"X": tick})
    assert left == 0
    # Reserve the routed contracts on the desk while the IOC is in flight.
    if reserve:
        side = tick.data.bids if sign < 0 else tick.data.asks
        side[px] -= 2
    first = engine(orders[0])[0].data
    assert first.remaining == 0 and first.limited_depth
    fresh = Depth({99: 3}, {100: 3}, False).events("X", 4, 4)
    engine(fresh[0])
    retry, _ = route("b", 4, sign * 2, px, px, venues, {"X": fresh[1]})
    assert engine(retry[0])[0].data.remaining == sign


def test_two_observations_from_an_unchanged_book_are_independent():
    book = Depth({99: 3}, {100: 3})
    private, first = book.events("X", 1, 2)
    later, second = book.events("X", 3, 4)
    first.data.asks[100] -= 2
    first.data.bids.clear()
    assert second.data == private.data == later.data == book == Depth({99: 3}, {100: 3})
