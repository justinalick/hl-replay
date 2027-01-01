"""A stable sweep uses one lookup for the whole set of working orders."""

from contextlib import closing

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.strategy import Intent
from hg_live.watchdog import Watchdog


def test_sweep_distinguishes_missing_rows_from_null_ids(tmp_path):
    with closing(Journal(tmp_path / "j", "0x" + "1" * 40, "SOL")) as journal:
        book, guard = Ledger(journal), Watchdog(journal)
        clients = tuple(f"0x{i:032x}" for i in range(25))
        db = journal.db
        with journal.tx() as tx:
            for name in reversed(clients):
                book.reserve(tx, Intent(name, 10, 1000000, 500, "mm"))
                book.step(tx, name, "attempt")

        assert set(guard.tick(100, 1000)) == set(clients)
        assert db.execute("SELECT count(*) FROM sweep WHERE oid IS NULL").fetchone()[0] == len(clients)
        assert book.ingest(dict(kind="status", client=clients[4], oid=19, status="open", leaves=10))
        assert book.ingest(dict(kind="status", client=clients[7], oid=20, status="canceled", leaves=0))
        remaining = set(clients) - {clients[7]}
        assert set(guard.tick(101, 1001)) == remaining
        assert db.execute("SELECT client,oid FROM sweep WHERE oid IS NOT NULL").fetchone()[:] == (
            clients[4], 19
        )

        sql = []
        db.set_trace_callback(sql.append)
        assert set(guard.tick(102, 1002)) == remaining
        db.set_trace_callback(None)
        assert db.execute("SELECT count(*) FROM events WHERE kind='cancel_requested'").fetchone()[0] == len(clients) + 1
        journal.stop("new epoch")
        assert set(guard.tick(103, 1003)) == remaining
        assert db.execute("SELECT count(*) FROM events WHERE kind='cancel_requested'").fetchone()[0] == 2 * len(clients)
        journal.verify(db)
        assert len([s for s in sql if "sweep" in s.lower()]) == 1
