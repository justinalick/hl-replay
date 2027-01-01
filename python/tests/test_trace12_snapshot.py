"""Each fill snapshot is separate from the immutable execution evidence."""

import json
from dataclasses import asdict
from io import StringIO

import hyperghost as hg
from hyperghost.execution_trace import Trace
from hyperghost.portfolio import Portfolio


def test_multiple_levels_and_signed_legs_preserve_the_serialized_shape():
    trace = Trace()
    desk = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[trace], impact=False)
    assert desk.step()
    bid = desk.submit("BTC", "bid", 903_300, 50_000_000, "ioc")
    ask = desk.submit("BTC", "ask", 500_000, 100, "ioc")
    assert desk.step()
    expected = [asdict(f) for f in desk.new_fills]
    actual = [f for r in trace.rows for f in r["fills"]]
    assert len(actual) > 2
    assert actual == expected
    assert {f["key"] for f in actual} == {bid, ask}
    assert any(f["signed"] < 0 for f in actual)
    stream = StringIO()
    trace.write(stream)
    encoded = [f for row in stream.getvalue().splitlines() for f in json.loads(row)["fills"]]
    assert encoded == json.loads(json.dumps(expected))
    actual[0]["lots"] = 0
    assert desk.new_fills[0].lots > 0
