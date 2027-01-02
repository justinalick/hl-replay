import pytest

import hyperghost as hg
from hyperghost.execution_trace import Trace
from hyperghost.portfolio import Portfolio


@pytest.mark.parametrize("phase", ["on_block", "on_clock", "between_steps"])
def test_partial_exit_withdrawal_stays_at_the_decision_cut(phase):
    class Withdraw:
        def act(self, desk):
            if desk.new_fills:
                desk.withdraw_all("BTC")

    setattr(Withdraw, phase, Withdraw.act)
    trace = Trace()
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[trace, Withdraw()])
    assert desk.step()
    key = desk.submit("BTC", "bid", 903_300, 50_000_000, "gtc")
    assert desk.step()
    if phase == "between_steps":
        assert trace.rows[-1]["after"]["status"] == "resting"
        desk.withdraw_all("BTC")
    assert desk.states[key].status == "canceled"
    assert trace.rows[-1]["after"] == desk.states[key]._asdict()
    assert trace.rows[-1]["reason"] == "canceled"
    assert trace.rows[-1]["ts_ns"] == desk.ts_ns
    assert sum(f["lots"] for row in trace.rows for f in row["fills"]) == desk.states[key].filled > 0
    count = len(trace.rows)
    assert desk.step()
    assert len(trace.rows) == count
