import hyperghost as hg
from hyperghost.portfolio import Portfolio


def test_pending_then_resting_forks_preserve_time_and_isolate_cancellation():
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())])
    desk.step()
    k = desk.submit("BTC", "bid", 500000, 100)
    branch = desk.fork()
    assert branch.step() and desk.states[k].status == "pending"
    assert desk.step() and desk.states == branch.states
    assert desk.states[k].status == "resting"
    twin = branch.fork()
    branch.cancel(k)
    for run in (branch, twin, desk):
        run.step()
    assert desk.states == twin.states and desk.ts_ns == branch.ts_ns
    assert branch.states[k].status == "canceled" and k in desk.open
    assert desk.depth("BTC") == branch.depth("BTC")
