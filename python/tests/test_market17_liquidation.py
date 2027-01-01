from types import SimpleNamespace

import hyperghost as hg
import pytest

from hyperghost.liquidation import Liquidator
from hyperghost.portfolio import Portfolio
from hyperghost.portfolio_margin import Margin


@pytest.mark.parametrize("pool_order", ["XY", "YX"])
@pytest.mark.parametrize("offset, payment", [(0, -1), (-1, 1)])
def test_liquidation_waits_for_funding_from_the_last_market(
    pool_order, offset, payment
):
    pending = {}

    def price(market, timestamp):
        if market in pending:
            margin.post("X", pending.pop(market))
        return 900_000

    class Funding:
        ready = False

        def on_clock(self, desk):
            if self.ready:
                # The payment becomes available with Y's next mark.
                pending["Y"] = payment
                self.ready = False

    margin = Margin(
        dict.fromkeys(pool_order, 20_000_000),
        {m: m for m in "XY"},
        {m: [(0, 10)] for m in "XY"},
        price,
    )
    funding = Funding()
    liq = Liquidator(margin, dict.fromkeys("XY", (850_000, 950_000)))
    replay = hg.OxfordReplay(*hg.fixture_paths())
    windows = [SimpleNamespace(_coin=m, _session=replay._session) for m in "XY"]
    desk = Portfolio(windows, hooks=[margin, funding, liq])
    assert desk.step()
    for m in "XY":
        desk.submit(m, "bid", 950_000, 100, "ioc")
    assert desk.step() and desk.positions == {"X": 100, "Y": 100}
    resting = desk.submit("X", "ask", 1_000_000, 20)
    h = margin.health(desk, "X")
    margin.post("X", int(h.maintenance - h.equity) + offset)
    funding.ready = True
    assert desk.step() and not pending
    if payment < 0:
        assert resting not in desk.open
        assert liq.blocked == {"X"}
        assert [k.market for k in liq.pending] == ["X"]
    else:
        assert resting in desk.open
        assert not liq.blocked and not liq.attempts
