"""Archived changes are already available in the ordered query."""

from hl_market import l4
from hl_market.depletion import Inventory


def test_read_archive_in_one_query_per_prefix(tmp_path):
    with l4.destination(tmp_path / "db", "node") as db:
        for t in range(50):
            event = dict(oid="maker", kind="add" if not t else "resize",
                         side="ask", px=10, size_after=t+1)
            l4.write(db, "BTC", "book", t, t, {}, [event])
        inv = Inventory(db, "buy", "node")
        statements = []
        db.set_trace_callback(statements.append)
        inv.archive(25)
        assert inv.levels[10] == {"maker": 25}
        inv.archive(50)
        assert inv.levels[10] == {"maker": 50}
        assert len(statements) == 2
