import hyperghost as hg
from hyperghost.portfolio import Portfolio
from hyperghost.deadman import DeadMan, NS, DAY
import pytest


def test_disconnect_failed_renewal_and_exact_expiry():
    s = DeadMan()
    p = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[s])
    p.step()
    k = p.submit("BTC", "bid", 500000, 100)
    t = p.ts_ns
    s.disconnect(p)
    s.schedule(t, t + 5 * NS)
    assert not s.schedule(t, t + 9 * NS, accepted=False)
    while p.ts_ns < t + 5 * NS:
        assert p.step()
    assert p.states[k].status == "canceled" and s.history[0][0] == t + 5 * NS
    assert s.exposure == {"BTC": 0}


def test_daily_budget_and_disarm():
    s = DeadMan()
    s.counts[0] = 10
    with pytest.raises(ValueError):
        s.schedule(0, 6 * NS)
    s.schedule(0, DAY)
    s.schedule(1, None)
    assert s.deadline is None
    with pytest.raises(ValueError):
        s.schedule(2, 4 * NS)


def test_disconnect_starts_a_fresh_exposure_interval():
    from types import SimpleNamespace

    s = DeadMan()
    desk = SimpleNamespace(ts_ns=1, positions={"BTC": 10})
    s.disconnect(desk)
    desk.positions["BTC"] += 3
    s.on_block(desk)
    s.disconnect(desk)
    assert s.exposure == {"BTC": 3}
    s.reconnect()
    desk.ts_ns = 2
    s.disconnect(desk)
    assert s.exposure == {"BTC": 0}
    desk.positions["BTC"] -= 1
    s.on_block(desk)
    assert s.exposure == {"BTC": -1}


def test_expiry_withdraws_a_cancel_still_in_flight_after_a_fill():
    replay = hg.OxfordReplay(*hg.fixture_paths())
    probe = Portfolio([replay])
    for _ in range(5):
        assert probe.step()
    deadline = probe.ts_ns

    s = DeadMan()
    p = Portfolio([replay], latency=3, hooks=[s])
    assert s.schedule(deadline - 5 * NS, deadline)
    assert p.step()
    key = p.submit("BTC", "bid", 2000000, 100, "ioc")
    assert p.step()
    p.cancel(key)
    assert p.step() and p.step()
    assert p.states[key].status == "filled" and not p.open
    assert key in p._pending_cancels
    assert p.step() and p.ts_ns == deadline
    assert not p.states[key].cancel_missed
    assert not p._pending_cancels and p.positions["BTC"] == 100
