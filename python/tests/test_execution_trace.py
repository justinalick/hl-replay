from io import StringIO
import json
import hyperghost as hg
from hyperghost.portfolio import Portfolio
from hyperghost.execution_trace import Trace


def test_immediate_cancel_during_submission_is_traced_in_order():
    class Cancel:
        def on_submit(self, desk, key):
            desk.cancel(key)

    replay = hg.OxfordReplay(*hg.fixture_paths())
    for trace_first in (False, True):
        trace = Trace()
        hooks = [trace, Cancel()] if trace_first else [Cancel(), trace]
        desk = Portfolio([replay], hooks=hooks)
        assert desk.step()
        key = desk.submit("BTC", "bid", 500000, 100)
        assert [row["event"] for row in trace.rows] == ["submit", "cancel"]
        assert trace.rows[1]["reason"] == "cancel_requested"
        assert trace.rows[1]["elapsed_ns"] == 0
        assert trace.rows[1]["before"] == trace.rows[0]["after"]
        assert desk.step()
        assert trace.rows[-1]["after"] == desk.states[key]._asdict()


def test_explain_rejections_fills_and_cancellation():
    tr = Trace()
    p = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[tr])
    p.step()
    p.submit("BTC", "bid", 1, 1)
    k = p.submit("BTC", "bid", 500000, 100)
    p.submit("BTC", "bid", 2000000, 100, "ioc")
    p.step()
    p.cancel(k)
    p.step()
    out = StringIO()
    tr.write(out)
    rows = [json.loads(line) for line in out.getvalue().splitlines()]
    assert rows[0]["reason"] == "grid_or_minimum"
    assert rows[-1]["reason"] == "canceled" and rows[-1]["before"]["ahead"] is not None
    assert sum(f["lots"] for r in rows for f in r["fills"]) == 100
    assert any(r["reason"] == "cancel_requested" for r in rows)


def test_terminal_cancel_matches_native():
    trace = Trace()
    p = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], latency=2, hooks=[trace])
    assert p.step()
    price = p.depth("BTC")[1][0][0] // 10 * 10 + 1000
    k = p.submit("BTC", "bid", price, 100, "ioc")
    assert p.step()
    p.cancel(k)
    assert p.step() and p.states[k].status == "filled"
    assert p.step() and p._books["BTC"].state(k.id)[3]
    assert p.states[k].cancel_missed
    assert any(r["reason"] == "cancel_missed" for r in trace.rows)


def test_repeated_cancels_report_the_first_miss_without_waiting_for_the_last():
    trace = Trace()
    p = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], latency=3, hooks=[trace])
    assert p.step()
    k = p.submit("BTC", "bid", 2000000, 100, "ioc")
    for _ in range(2):
        assert p.step()
        p.cancel(k)
    assert p.step() and p.states[k].status == "filled"
    assert not p.states[k].cancel_missed
    assert p.step() and p.states[k].cancel_missed
    assert trace.rows[-1]["reason"] == "cancel_missed"
    assert p.step() and not p._pending_cancels
    assert sum(r["reason"] == "cancel_missed" for r in trace.rows) == 1


def test_shared_trace_keeps_portfolio_clocks_and_order_ids_separate():
    trace = Trace()
    replay = hg.OxfordReplay(*hg.fixture_paths())
    first, second = (Portfolio([replay], hooks=[trace]) for _ in range(2))
    assert first.step()
    key = first.submit("BTC", "bid", 500000, 100)
    assert second.step() and second.step()
    other = second.submit("BTC", "bid", 500000, 100)
    assert key == other and first.ts_ns != second.ts_ns
    second.cancel(other)
    first.cancel(key)
    assert [r["event"] for r in trace.rows] == ["submit", "submit", "cancel", "cancel"]
    assert all(r["elapsed_ns"] == 0 for r in trace.rows)
    assert trace.rows[1]["before"] is None


def test_fork_carries_active_trace_and_original_submission_time():
    trace = Trace()
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[trace])
    assert desk.step()
    key = desk.submit("BTC", "bid", 500000, 100)
    branch = desk.fork()
    other = branch.hooks[0]
    assert branch.step()
    branch.cancel(key)
    assert [r["event"] for r in other.rows] == ["submit", "transition", "cancel"]
    assert other.rows[-1]["elapsed_ns"] == branch.ts_ns - desk.ts_ns > 0
    assert [r["event"] for r in trace.rows] == ["submit"]
    assert desk.step()
    assert trace.rows == other.rows[:2]


def test_fork_of_a_shared_trace_keeps_each_submission_clock():
    trace = Trace()
    replay = hg.OxfordReplay(*hg.fixture_paths())
    first, second = (Portfolio([replay], hooks=[trace]) for _ in range(2))
    assert first.step() and second.step() and second.step()
    key = first.submit("BTC", "bid", 500000, 100)
    other = second.submit("BTC", "bid", 500000, 100)
    assert key == other and first.ts_ns != second.ts_ns
    fork = first.fork()
    starts = first.ts_ns, second.ts_ns, fork.ts_ns
    for desk, start in zip((first, second, fork), starts):
        assert desk.step()
        row = desk.hooks[0].rows[-1]
        assert row["event"] == "transition"
        assert row["before"]["status"] == "pending"
        assert row["elapsed_ns"] == desk.ts_ns - start > 0
