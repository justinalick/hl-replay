import pytest
from hyperghost.depth_hedge import Depth, Exchange, Venue, route


@pytest.mark.parametrize("sign", [-1, 1])
def test_only_consumed_levels_need_history_across_top_quotes(sign):
    venues = {"X": Venue(2, 0, 0, 0, 10)}
    exchange = Exchange(venues)

    def update(t, price, count, *, complete=False, trade=False):
        book = Depth({price: count}, {price + 1: count}, complete)
        event, tick = book.events("X", t, t)
        exchange(event)
        if trade:
            limit = price if sign < 0 else price + 1
            orders, _ = route(str(t), t, sign * 4, limit, limit, venues, {"X": tick})
            return exchange(orders[0])[0].data.remaining

    assert update(0, 100, 3, trade=True) == 0
    for t in range(1, 501):
        update(t, 100 + t, 3)
    # An untouched price has no depletion to carry across a truncated gap.
    assert sum(map(len, exchange._left.values())) == 1
    assert update(501, 100, 3, trade=True) == sign * 2
    assert update(502, 100, 4, trade=True) == sign * 2
    update(503, 200, 1, complete=True)
    assert update(504, 100, 3, trade=True) == 0
