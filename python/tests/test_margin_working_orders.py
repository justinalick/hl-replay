from types import SimpleNamespace

import pytest

from hyperghost.portfolio import Key, Request
from hyperghost.portfolio_margin import Margin


class Orders(dict):
    visits = 0

    def items(self):
        for pair in super().items():
            self.visits += 1
            yield pair


def test_cross_pool_orders_visited_once_with_partial_fills_and_tier_changes():
    margin = Margin(
        {"cross": 500, "other": 0},
        {"X": "cross", "Y": "cross", "Z": "other"},
        {m: ((0, 10), (100, 5)) for m in "XYZ"},
        {"X": 10, "Y": 20},
    )
    orders = Orders({
        Key("X", 1): Request("X", "bid", 12, 10, "ioc", "maker"),
        Key("X", 2): Request("X", "ask", 9, 8, "ioc", "maker"),
        Key("Y", 1): Request("Y", "ask", 25, 3, "gtc", "maker"),
        Key("Z", 1): Request("Z", "bid", 10, 10, "gtc", "maker"),
    })
    desk = SimpleNamespace(
        positions={"X": 3, "Y": -2}, open=orders, ts_ns=1,
        states={key: SimpleNamespace(filled=3 if key == Key("X", 1) else 0) for key in orders},
    )
    # X ranges from -5 to +10, reserving 20 and 7*2 + 8 in adverse fills.
    # Y ranges from -5 to -2, reserving 20. Its favorable limit gives no credit.
    assert margin.health(desk, "cross") == (490, 62, 3.5)
    assert orders.visits == len(orders)
    # Two additional Y bids move the long endpoint only to flat. The
    # initial charge is unchanged except for their two adverse ticks.
    extra = Request("Y", "bid", 21, 2, "gtc", "new")
    assert margin.health(desk, "cross", extra) == (490, 64, 3.5)
    assert margin.health(desk, "cross") == (490, 62, 3.5)


@pytest.mark.parametrize("override", [False, True])
def test_withdrawal_by_mark_callback_affects_later_market(override):
    def price(market, timestamp):
        assert market == "X"
        desk.open.clear()
        return 10

    margin = Margin(
        {"cross": 500}, {"X": "cross", "Y": "cross"},
        {m: ((0, 10),) for m in "XY"}, {},
    )
    key = Key("Y", 1)
    desk = SimpleNamespace(
        positions={"X": 1, "Y": 0}, ts_ns=1,
        open={key: Request("Y", "bid", 10, 10, "gtc", "maker")},
        states={key: SimpleNamespace(filled=0)},
    )
    if override:
        margin.price = price
    else:
        margin.marks = price
    assert margin.health(desk, "cross") == (510, 1, 0.5)
