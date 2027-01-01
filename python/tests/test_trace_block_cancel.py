import pytest

import hyperghost as hg
from hyperghost.execution_trace import Trace
from hyperghost.portfolio import Portfolio


@pytest.mark.parametrize("price, lots", [(500_000, 100), (903_300, 50_000_000)])
def test_matching_precedes_a_cancel_from_an_earlier_accounting_hook(price, lots):
    class Cancel:
        def on_block(self, desk):
            for key in desk.open:
                desk.cancel(key)

    replay = hg.OxfordReplay(*hg.fixture_paths())
    traces = []
    for trace_first in (True, False):
        trace = Trace()
        hooks = [trace, Cancel()] if trace_first else [Cancel(), trace]
        desk = Portfolio([replay], hooks=hooks)
        assert desk.step()
        key = desk.submit("BTC", "bid", price, lots, "gtc")
        assert desk.step()
        assert desk.states[key].status == "resting"
        assert bool(desk.new_fills) == (price == 903_300)
        assert [r["event"] for r in trace.rows] == ["submit", "transition", "cancel"]
        _, change, cancel = trace.rows
        assert change["before"]["status"] == "pending"
        assert change["after"] == cancel["before"] == cancel["after"]
        assert sum(f["lots"] for f in change["fills"]) == desk.states[key].filled
        assert not cancel["fills"] and cancel["reason"] == "cancel_requested"
        traces.append(trace.rows)
    assert traces[0] == traces[1]


def test_a_second_change_in_the_same_cut_cannot_replay_the_fill():
    class CancelAndWithdraw:
        def on_block(self, desk):
            if desk.open:
                desk.cancel(next(iter(desk.open)))
                desk.withdraw_all("BTC")

    trace = Trace()
    replay = hg.OxfordReplay(*hg.fixture_paths())
    desk = Portfolio([replay], hooks=[CancelAndWithdraw(), trace])
    assert desk.step()
    key = desk.submit("BTC", "bid", 903_300, 50_000_000, "gtc")
    assert desk.step()
    assert desk.states[key].status == "canceled"
    assert trace.rows[-1]["reason"] == "canceled"
    total = sum(f["lots"] for r in trace.rows for f in r["fills"])
    assert total == desk.states[key].filled > 0


@pytest.mark.parametrize("during_block", [False, True])
def test_withdrawal_inside_cancel_callback_keeps_the_original_clock(during_block):
    class Withdraw:
        def on_block(self, desk):
            if during_block and desk.open:
                desk.cancel(next(iter(desk.open)))

        def on_cancel(self, desk, key):
            desk.withdraw_all(key.market)

    trace = Trace()
    replay = hg.OxfordReplay(*hg.fixture_paths())
    desk = Portfolio([replay], hooks=[Withdraw(), trace])
    assert desk.step()
    sent = desk.ts_ns
    key = desk.submit("BTC", "bid", 500_000, 100)
    assert desk.step()
    if not during_block:
        desk.cancel(key)
    cancel = trace.rows[-1]
    assert cancel["event"] == "cancel"
    assert cancel["elapsed_ns"] == desk.ts_ns - sent > 0
    assert cancel["before"] is not None
    assert cancel["after"]["status"] == "canceled"


def test_an_unchanged_order_cannot_be_canceled_ahead_of_another_orders_fill():
    class Cancel:
        key = None

        def on_block(self, desk):
            if self.key is not None:
                desk.cancel(self.key)

    traces = []
    replay = hg.OxfordReplay(*hg.fixture_paths())
    for trace_first in (True, False):
        trace, cancel = Trace(), Cancel()
        hooks = [trace, cancel] if trace_first else [cancel, trace]
        desk = Portfolio([replay], hooks=hooks)
        assert desk.step()
        maker = desk.submit("BTC", "bid", 500_000, 100)
        assert desk.step()
        cancel.key = maker
        ioc = desk.submit("BTC", "bid", 2_000_000, 100, "ioc")
        assert desk.step()
        assert desk.states[ioc].filled == 100
        assert trace.rows[-2]["reason"] == "execution"
        assert trace.rows[-1]["reason"] == "cancel_requested"
        traces.append(trace.rows)
    assert traces[0] == traces[1]
