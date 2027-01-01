from contextlib import closing

import pytest
from hl_market import execution, store


@pytest.mark.parametrize("source", ["node-live", None])
def test_deciding_on_a_close_only_checks_the_prefix_once(tmp_path, source):
    with closing(store.open_db(tmp_path / "tape", True)) as db:
        book = dict(bids=[[99, 1]], asks=[[101, 1]])
        if source:
            book["source"] = source
        store.append(db, [("X", "book", i, i, book) for i in range(20)])
        trace = []
        db.set_trace_callback(trace.append)
        assert execution.execute(db, "X", "exchange_ms", 20, "buy", 1)["vwap"] == 101
        db.set_trace_callback(None)
        assert sum("json_extract" in sql for sql in trace) == 1
        db.execute("UPDATE events SET exchange_ms=21 WHERE seq=1")
        with pytest.raises(ValueError, match="late"):
            execution.execute(db, "X", "exchange_ms", 20, "buy", 1)
