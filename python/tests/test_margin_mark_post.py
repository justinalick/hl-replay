from types import SimpleNamespace

import pytest

from hyperghost.portfolio import Refused, Request
from hyperghost.portfolio_margin import Margin


@pytest.mark.parametrize("cash,payment", [(100, -1), (99, 1)])
def test_funding_posted_while_reading_a_mark_counts_for_this_order(cash, payment):
    pending = {("X", 1): payment}

    def mark(market, timestamp):
        # The price feed also delivers a funding payment once per cut.
        delta = pending.pop((market, timestamp), None)
        if delta is not None:
            account.post(market, delta)
        return 100

    account = Margin({"cross": cash}, {"X": "cross"}, {"X": [(0, 10)]}, mark)
    desk = SimpleNamespace(positions={"X": 0}, open={}, ts_ns=1, decimals=lambda m: (4, 2))
    order = Request("X", "bid", 100, 10, "gtc", "trader")
    if payment < 0:
        with pytest.raises(Refused, match="insufficient free margin"):
            account.before_submit(desk, order)
    else:
        account.before_submit(desk, order)
    assert account.health(desk, "cross", order).free == cash + payment - 100
