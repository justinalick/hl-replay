from io import StringIO
import json
import hyperghost as hg
from hyperghost.portfolio import Portfolio
from hyperghost.execution_trace import Trace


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
