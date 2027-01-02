import pytest

import hyperghost as hg
from hyperghost.execution_trace import Trace
from hyperghost.portfolio import Portfolio


@pytest.mark.parametrize("phase", ["on_block", "on_clock", "between_steps"])
@pytest.mark.parametrize("trace_first", [True, False])
def test_partial_exit_withdrawal_stays_at_the_decision_cut(phase, trace_first):
    class Withdraw:
        def act(self, desk):
            if desk.new_fills:
                desk.withdraw_all("BTC")

    setattr(Withdraw, phase, Withdraw.act)
    trace = Trace()
    hooks = [trace, Withdraw()] if trace_first else [Withdraw(), trace]
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=hooks)
    assert desk.step()
    key = desk.submit("BTC", "bid", 903_300, 50_000_000, "gtc")
    assert desk.step()
    if phase == "between_steps":
        assert trace.rows[-1]["after"]["status"] == "resting"
        desk.withdraw_all("BTC")
    assert desk.states[key].status == "canceled"
    assert trace.rows[-1]["after"] == desk.states[key]._asdict()
    assert trace.rows[-2]["reason"] == "execution"
    assert trace.rows[-2]["after"]["status"] == "resting"
    assert trace.rows[-1]["reason"] == "canceled"
    assert trace.rows[-1]["ts_ns"] == desk.ts_ns
    assert sum(f["lots"] for row in trace.rows for f in row["fills"]) == desk.states[key].filled > 0
    count = len(trace.rows)
    assert desk.step()
    assert len(trace.rows) == count


def test_earlier_submission_hook_withdraws_new_pending_order():
    class Withdraw:
        def on_submit(self, desk, key):
            desk.withdraw_all(key.market)

    trace = Trace()
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[Withdraw(), trace])
    assert desk.step()
    key = desk.submit("BTC", "bid", 500_000, 100)
    assert [row["event"] for row in trace.rows] == ["submit", "transition"]
    submitted, canceled = trace.rows
    assert submitted["after"]["status"] == "pending"
    assert submitted["after"] == canceled["before"]
    assert canceled["after"] == desk.states[key]._asdict()
    assert canceled["reason"] == "canceled"
    assert submitted["ts_ns"] == canceled["ts_ns"] == desk.ts_ns
