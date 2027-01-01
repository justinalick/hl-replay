from types import SimpleNamespace

import hyperghost as hg
import pytest

from hyperghost.portfolio import Portfolio
from hyperghost.portfolio_margin import Margin


@pytest.mark.parametrize("pool_order", ["XY", "YX"])
@pytest.mark.parametrize("offset, payment", [(0, -1), (-1, 1)])
def test_history_includes_funding_received_with_another_pools_mark(
    pool_order, offset, payment
):
    calls = []
    pending = {}

    def price(market, timestamp):
        calls.append((market, timestamp))
        if market in pending:
            margin.post("X", pending.pop(market))
        return 900_000

    margin = Margin(
        dict.fromkeys(pool_order, 20_000_000),
        {m: m for m in "XY"},
        {m: [(0, 10)] for m in "XY"},
        price,
    )
    replay = hg.OxfordReplay(*hg.fixture_paths())
    windows = [SimpleNamespace(_coin=m, _session=replay._session) for m in "XY"]
    desk = Portfolio(windows, hooks=[margin])
    assert desk.step()
    desk.submit("X", "bid", 950_000, 100, "ioc")
    desk.submit("Y", "ask", 850_000, 100, "ioc")
    assert desk.step() and desk.positions == {"X": 100, "Y": -100}

    # Put X at maintenance or one atom below it before the next payment.
    prior = margin.history[-1][1]
    margin.post("X", 4_500_000 + offset - prior["X"].equity)
    pending["Y"] = payment
    calls.clear()
    assert desk.step()
    assert calls == [(m, desk.ts_ns) for m in pool_order]
    current = margin.history[-1][1]
    assert current["X"] == (4_500_000 + offset + payment, 9_000_000, 4_500_000)
    assert current["Y"] == prior["Y"]
    assert desk.step() and margin.history[-1][1] == current
