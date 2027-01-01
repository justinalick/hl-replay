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


def test_all_breached_pools_are_fenced_before_the_first_order_callback():
    from hyperghost.portfolio import Refused, Request

    margin = Margin(
        {"a": 0, "b": 0},
        {"X": "a", "Y": "b"},
        {m: [(0, 10)] for m in "XY"},
        {"X": 100, "Y": 100},
    )
    for market in "XY":
        margin.post(market, -9800)
    liq = Liquidator(margin, {m: (80, 120) for m in "XY"})
    withdrawn = []

    def submit(market, side, price, lots, tif, *, owner):
        liq.before_submit(desk, Request(market, side, price, lots, tif, owner))
        if market == "X":
            # An on_submit hook tries a discretionary reduction in the
            # other pool. Margin alone allows this order.
            nested = Request("Y", "ask", 80, 10, "ioc", "hedge")
            margin.before_submit(desk, nested)
            with pytest.raises(Refused, match="pool in liquidation"):
                liq.before_submit(desk, nested)
            assert withdrawn == ["X", "Y"]
        return Key(market, 0)

    desk = NS(
        positions={"X": 100, "Y": 100}, open={}, ts_ns=1, new_fills=[],
        withdraw_all=withdrawn.append, submit=submit, decimals=lambda m: (4, 2),
    )
    liq.on_clock(desk)
    assert set(liq.pending) == {Key("X", 0), Key("Y", 0)}


@pytest.mark.parametrize("was_breached", [False, True])
def test_submission_cash_post_changes_next_pool_assessment(was_breached):
    from hyperghost.portfolio import Request

    margin = Margin(
        {"a": 0, "b": 0}, {"X": "a", "Y": "b"},
        {m: [(0, 10)] for m in "XY"}, {"X": 100, "Y": 100},
    )
    margin.post("X", -9800)
    if was_breached:
        margin.post("Y", -9800)
    liq = Liquidator(margin, {m: (80, 120) for m in "XY"})

    def submit(market, side, price, lots, tif, *, owner):
        liq.before_submit(desk, Request(market, side, price, lots, tif, owner))
        if market == "X":
            margin.post("Y", 9800 if was_breached else -9800)
        return Key(market, 0)

    desk = NS(
        positions={"X": 100, "Y": 100}, open={}, ts_ns=1, new_fills=[],
        withdraw_all=lambda m: None, submit=submit,
    )
    liq.on_clock(desk)
    assert (Key("Y", 0) in liq.pending) == (not was_breached)
    assert ("b" in liq.blocked) == (not was_breached)


@pytest.fixture
def two_pools():
    import hyperghost as hg
    from hyperghost.portfolio import Portfolio

    marks = dict.fromkeys("XY", 900000)
    margin = Margin(
        dict.fromkeys("XY", 20000000), {m: m for m in "XY"},
        {m: [(0, 10)] for m in "XY"}, marks,
    )

    def start(other, *, shared=False):
        if shared:
            margin.pools["Y"] = "X"
            margin.cash["X"] += margin.cash.pop("Y")
        # Two independent native cursors over the same simultaneous cuts.
        replay = hg.OxfordReplay(*hg.fixture_paths())
        windows = [NS(_coin=m, _session=replay._session) for m in "XY"]
        liq = Liquidator(margin, {m: (850000, 950000) for m in "XY"}, threshold=1)
        desk = Portfolio(windows, hooks=[margin, liq, other])
        assert desk.step()
        for market in "XY":
            desk.submit(market, "bid", 950000, 100, "ioc")
        assert desk.step() and desk.positions == {"X": 100, "Y": 100}
        return desk, liq

    return marks, margin, start


def test_two_native_books_block_reentry_across_breached_pools(two_pools):
    from hyperghost.portfolio import Refused

    class Reenter:
        tried = False

        def on_submit(self, desk, key):
            if key.market == "X" and desk.orders[key].owner == "liquidator":
                self.tried = True
                with pytest.raises(Refused, match="liquidation"):
                    desk.submit("Y", "ask", 850000, 20, "ioc")

    marks, _, start = two_pools
    other = Reenter()
    desk, liq = start(other)
    marks.update(X=650000, Y=650000)
    assert desk.step()
    assert other.tried and {k.market for k in liq.pending} == {"X", "Y"}


@pytest.mark.parametrize("was_breached", [False, True])
def test_refused_admission_cash_post_changes_next_pool_assessment(two_pools, was_breached):
    from hyperghost.portfolio import Refused

    class RejectFirst:
        def before_submit(self, desk, request):
            if request.market == "X" and request.owner == "liquidator":
                margin.post("Y", 40_000_000 if was_breached else -40_000_000)
                raise Refused("halted")

    marks, margin, start = two_pools
    desk, liq = start(RejectFirst())
    marks["X"] = 650000
    if was_breached:
        marks["Y"] = 650000
    assert desk.step()
    assert {k.market for k in liq.pending} == (set() if was_breached else {"Y"})
    assert liq.blocked == ({"X"} if was_breached else {"X", "Y"})


@pytest.mark.parametrize("refuse", [True, False])
def test_cash_recovery_stops_later_legs_of_shared_pool(two_pools, refuse):
    from hyperghost.portfolio import Refused

    seen = []

    class Restore:
        def before_submit(self, desk, request):
            if request.owner == "liquidator":
                seen.append(request.market)
                if request.market == "X":
                    margin.post("X", 40_000_000)
                    if refuse:
                        raise Refused("halted")

    marks, margin, start = two_pools
    desk, liq = start(Restore(), shared=True)
    marks.update(X=650000, Y=650000)
    assert desk.step()
    assert seen == ["X"]
    assert {k.market for k in liq.pending} == (set() if refuse else {"X"})
    assert liq.blocked == (set() if refuse else {"X"})


def test_refusal_after_recovery_releases_pool_even_without_another_leg():
    from hyperghost.portfolio import Refused, Request

    margin = Margin(
        {"pool": 0}, dict.fromkeys("XY", "pool"),
        {m: [(0, 10)] for m in "XY"}, dict.fromkeys("XY", 100),
    )
    margin.post("X", -9800)
    liq = Liquidator(margin, {m: (80, 120) for m in "XY"})

    def submit(market, side, price, lots, tif, *, owner):
        liq.before_submit(desk, Request(market, side, price, lots, tif, owner))
        margin.post(market, 9800)
        raise Refused("halted")

    desk = NS(
        positions={"X": 100, "Y": 0}, open={}, ts_ns=1, new_fills=[],
        withdraw_all=lambda m: None, submit=submit,
    )
    liq.on_clock(desk)
    assert not liq.pending
    liq.before_submit(desk, Request("Y", "bid", 80, 10, "gtc", "maker"))
