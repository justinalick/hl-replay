"""An untimed native update invalidates the old exchange-clock ladder."""

import pytest
from hl_market import execution, l4


@pytest.mark.parametrize("policy", ["asof", "next"])
def test_delayed_execution_cannot_skip_an_untimed_native_close(tmp_path, policy):
    with l4.destination(tmp_path / "db", "node-live") as db:
        for recv, ts, ask in [(1, 1, 101), (2, None, 151), (4, 4, 121)]:
            book = dict(source="node-live", bids=[[99, 1]], asks=[[ask, 1]])
            l4.write(db, "X", "book", recv, ts, book, orders=[])
        kwargs = dict(at_seq=1, latency_ms=1, execution_policy=policy)
        r = execution.execute(db, "X", "exchange_ms", 3, "buy", 1, **kwargs)
        assert r["stop"] == "untimed_book" and r["filled"] == 0
        assert r["missed"][0]["reason"] == "untimed_book"
        receipt = execution.execute(db, "X", "recv", 3, "buy", 1, **kwargs)
        assert receipt["vwap"] == 151
