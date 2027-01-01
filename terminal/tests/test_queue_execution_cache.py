"""A scheduled walk has a private cache only for its own read snapshot."""

from hl_market import execution, l4


def test_pinned_execution_decodes_each_queue_once(tmp_path):
    with l4.destination(tmp_path / "db", "node-live") as db:
        queues = l4.Queues()
        order = dict(side="ask", px=101, oid="1", sz=1)
        book = dict(source="node-live", bids=[[99, 1]], asks=[[101, 1]])
        with db:
            for t in range(20):
                l4.write(db, "X", "book", t, t, book, [order], queues)

        def run():
            return execution.execute(
                db, "X", "recv", 20, "buy", 20, at_seq=1, slices=20, interval_ms=1
            )

        expected = run()
        assert expected["filled"] == 1
        db.execute("BEGIN")
        trace = []
        db.set_trace_callback(trace.append)
        assert run() == expected
        db.set_trace_callback(None)
        assert sum("FROM orders" in sql for sql in trace) == 20
        # A provisional parent must never leak into a later execution.
        other = l4.Queues().pack("X", 1, [dict(order, sz=0.5)])
        db.execute("UPDATE orders SET payload=? WHERE seq=1", (other,))
        assert run()["inventory"] == "mixed"
        db.rollback()
        assert run() == expected
