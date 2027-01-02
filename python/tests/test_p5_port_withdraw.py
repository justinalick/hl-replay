from types import SimpleNamespace

import hyperghost as hg
import pytest

from hyperghost.portfolio import Portfolio, Refused
from hyperghost.portfolio_margin import Margin


def make_desk(pools, pending, calls):
    def mark(m, t):
        calls.append(m)
        if m in pending:
            desk.withdraw_all(pending.pop(m))
        return 900_000

    account = Margin(
        dict.fromkeys(pools.values(), 18_000_000), pools,
        {m: [(0, 10)] for m in pools}, mark,
    )
    tape = hg.OxfordReplay(*hg.fixture_paths())
    windows = [SimpleNamespace(_coin=m, _session=tape._session) for m in pools]
    desk = Portfolio(windows, hooks=[account])
    assert desk.step()
    return desk, account


@pytest.mark.parametrize("withdraw", [True, False])
def test_admission_prices_only_working_orders_after_mark_withdrawal(withdraw):
    pending, calls = {}, []
    desk, account = make_desk({"X": "c"}, pending, calls)
    old = desk.submit("X", "bid", 800_000, 200)
    assert desk.step() and desk.states[old].status == "resting"
    calls.clear()
    if withdraw:
        pending["X"] = "X"
        new = desk.submit("X", "bid", 800_000, 200)
        assert list(desk.open) == [new]
    else:
        with pytest.raises(Refused):
            desk.submit("X", "bid", 800_000, 200)
        assert list(desk.open) == [old]
    assert calls == ["X"]
    assert account.health(desk, "c").free == 0


@pytest.mark.parametrize("isolated", [False, True])
@pytest.mark.parametrize("withdrawn", ["X", "Y"])
def test_history_releases_reservations_across_markets(isolated, withdrawn):
    pending, calls = {}, []
    pools = {"X": "a", "Y": "b" if isolated else "a"}
    desk, account = make_desk(pools, pending, calls)
    for m in pools:
        desk.submit(m, "bid", 800_000, 100)
    pending["Y" if withdrawn == "X" else "X"] = withdrawn
    calls.clear()
    assert desk.step()
    assert calls == (["X", "Y"] if withdrawn == "X" else ["X"])
    assert [key.market for key in desk.open] == [m for m in pools if m != withdrawn]
    assert account.history[-1][1] == {p: account.health(desk, p) for p in account.cash}


def test_custom_health_still_handles_each_pool_and_receives_late_funding():
    calls = []

    class Account(Margin):
        def health(self, desk, pool, extra=None):
            calls.append(pool)
            if pool == "b":
                self.post("X", -1)
            return super().health(desk, pool, extra)

    account = Account(
        {"a": 1, "b": 2}, {"X": "a", "Y": "b"},
        {m: [(0, 10)] for m in "XY"}, {},
    )
    desk = SimpleNamespace(ts_ns=1, open={}, positions={"X": 0, "Y": 0}, new_fills=[])
    account.on_block(desk)
    assert calls == ["a", "b"]
    assert account.history == [(1, {"a": (0, 0, 0), "b": (2, 0, 0)})]
