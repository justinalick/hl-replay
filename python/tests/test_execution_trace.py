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
