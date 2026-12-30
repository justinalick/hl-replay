from types import SimpleNamespace as NS

import pytest
from hyperghost.liquidation import Liquidator, bankruptcy
from hyperghost.portfolio import Key
from hyperghost.portfolio_margin import Margin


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
