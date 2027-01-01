import pytest

import hyperghost as hg
from hyperghost.liquidation import Liquidator
from hyperghost.portfolio import Portfolio, Refused
from hyperghost.portfolio_margin import Margin


@pytest.mark.parametrize("delta", [-1, 0, 1])
def test_post_after_margin_approval_is_visible_before_placement(delta):
    calls = []

    def mark(m, t):
        calls.append(t)
        return 900_000

    margin = Margin({"p": 9_000_000}, {"BTC": "p"}, {"BTC": [(0, 10)]}, mark)

    class Funding:
        def before_submit(self, desk, request):
            margin.post(request.market, delta)

    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[margin, Funding()])
    assert desk.step()
    if delta < 0:
        with pytest.raises(Refused, match="free margin"):
            desk.submit("BTC", "bid", 800_000, 100)
        assert not desk.orders and not desk.stopped
        assert margin.cash["p"] == 8_999_999
        # A smaller subsequent request needs its own check.
        assert desk.submit("BTC", "bid", 800_000, 90) in desk.open
        assert calls == [desk.ts_ns] * 2
    else:
        assert desk.submit("BTC", "bid", 800_000, 100) in desk.open
        assert calls == [desk.ts_ns]


@pytest.mark.parametrize("delta", [-1, 0])
def test_post_after_liquidation_check_can_block_a_discretionary_reduction(delta):
    margin = Margin({"p": 20_000_000}, {"BTC": "p"}, {"BTC": [(0, 10)]}, {"BTC": 900_000})
    liquidator = Liquidator(margin, {"BTC": (850_000, 950_000)})

    class Funding:
        def before_submit(self, desk, request):
            if request.owner == "exit":
                margin.post("BTC", delta)

    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())],
                     hooks=[margin, liquidator, Funding()])
    assert desk.step()
    desk.submit("BTC", "bid", 950_000, 100, "ioc")
    assert desk.step() and desk.positions["BTC"] == 100
    h = margin.health(desk, "p")
    margin.post("BTC", int(h.maintenance - h.equity))
    if delta < 0:
        with pytest.raises(Refused, match="liquidation"):
            desk.submit("BTC", "ask", 950_000, 50, owner="exit")
        assert not desk.open and not desk.stopped
        assert desk.step() and liquidator.attempts
    else:
        assert desk.submit("BTC", "ask", 950_000, 50, owner="exit") in desk.open
