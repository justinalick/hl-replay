from types import SimpleNamespace as NS

import pytest
from hyperghost.liquidation import Liquidator, bankruptcy
from hyperghost.portfolio import Key
from hyperghost.portfolio_margin import Margin


def test_clock_hook_before_liquidator_cannot_enter_a_breached_pool():
    import hyperghost as hg
    from hyperghost.portfolio import Portfolio, Refused

    class Early:
        tried = False

        def on_clock(self, desk):
            if mark["BTC"] == 650000:
                self.tried = True
                with pytest.raises(Refused, match="liquidation"):
                    desk.submit("BTC", "ask", 850000, 20, "ioc")

    mark = {"BTC": 900000}
    margin = Margin({"pool": 20000000}, {"BTC": "pool"}, {"BTC": [(0, 10)]}, mark)
    liq = Liquidator(margin, {"BTC": (850000, 950000)}, threshold=1)
    early = Early()
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[margin, early, liq])
    assert desk.step()
    desk.submit("BTC", "bid", 950000, 100, "ioc")
    assert desk.step() and desk.positions["BTC"] == 100
    mark["BTC"] = 650000
    assert desk.step()
    assert early.tried and len(liq.attempts) == 1


def test_same_cut_post_cannot_reuse_an_earlier_health_assessment():
    from hyperghost.portfolio import Refused, Request

    margin = Margin({"a": 0}, {"X": "a"}, {"X": [(0, 10)]}, {"X": 100})
    liq = Liquidator(margin, {"X": (80, 120)})
    desk = NS(positions={"X": 100}, open={}, new_fills=[], ts_ns=1)
    liq.on_clock(desk)
    margin.post("X", -9800)
    with pytest.raises(Refused, match="pool in liquidation"):
        liq.before_submit(desk, Request("X", "ask", 80, 10, "ioc", "strategy"))


def test_partial_then_cooldown_sweep_and_slippage():
    a = Margin({"c": 0}, {"X": "c"}, {"X": [(0, 10)]}, {"X": 100})
    a.post("X", -9800)
    l = Liquidator(a, {"X": (80, 120)}, threshold=5000)
    d = NS(
        positions={"X": 100},
        open={},
        ts_ns=0,
        new_fills=[],
        withdraw_all=lambda m: None,
        submit=lambda *args, **kw: Key("X", len(l.attempts)),
    )
    l.on_clock(d)
    assert l.attempts[0][2:] == (20, 98, True)
    with pytest.raises(ValueError):
        l.before_submit(d, NS(market="X"))
    d.new_fills = [NS(key=Key("X", 0), signed=-20, price=95)]
    d.positions["X"] = 80
    a.post("X", 1900)
    d.ts_ns = 1
    l.on_clock(d)
    assert l.attempts[-1][2] == 80 and l.executions[0][1] == 100
    assert bankruptcy(-10, 100, 50) == 105 and bankruptcy(0, 10, 10) is None


def test_healthy_pool_unchanged():
    a = Margin({"c": 10}, {"X": "c"}, {"X": [(0, 10)]}, {"X": 100})
    l = Liquidator(a, {"X": (1, 200)})
    l.on_clock(NS(positions={"X": 0}, open={}, new_fills=[], ts_ns=1))
    assert not l.attempts


def test_recovered_margin_stays_fenced_until_pending_reduction_resolves():
    a = Margin({"c": 0}, {"X": "c"}, {"X": [(0, 10)]}, {"X": 100})
    a.post("X", -9800)
    l = Liquidator(a, {"X": (80, 120)})
    k = Key("X", 1)
    d = NS(
        positions={"X": 100},
        open={},
        ts_ns=1,
        new_fills=[],
        withdraw_all=lambda m: None,
        submit=lambda *args, **kw: k,
    )
    l.on_clock(d)
    d.open[k] = NS(lots=100, side="ask", price=80)
    d.states = {k: NS(filled=0)}
    a.post("X", 1000)
    d.ts_ns = 2
    l.on_clock(d)
    with pytest.raises(ValueError, match="liquidation"):
        l.before_submit(d, NS(market="X"))
    d.open.clear()
    d.ts_ns = 3
    l.on_clock(d)
    l.before_submit(d, NS(market="X"))


def test_liquidation_submission_does_not_unfreeze_other_hooks():
    import hyperghost as hg
    from hyperghost.portfolio import Portfolio, Refused

    class Reenter:
        tried = False

        def on_submit(self, desk, key):
            if desk.orders[key].owner == "liquidator" and not self.tried:
                self.tried = True
                # This also reduces the position, so Margin alone allows it.
                with pytest.raises(Refused, match="liquidation"):
                    desk.submit("BTC", "ask", 850000, 20, "ioc", owner="liquidator")

    mark = {"BTC": 900000}
    ledger = Margin({"pool": 20000000}, {"BTC": "pool"}, {"BTC": [(0, 10)]}, mark)
    liq = Liquidator(ledger, {"BTC": (850000, 950000)}, threshold=1)
    other = Reenter()
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[ledger, liq, other])
    assert desk.step()
    desk.submit("BTC", "bid", 950000, 100, "ioc")
    assert desk.step() and desk.positions["BTC"] == 100
    mark["BTC"] = 650000
    assert desk.step()
    assert other.tried and len(liq.attempts) == 1
    assert list(desk.open) == list(liq.pending)
