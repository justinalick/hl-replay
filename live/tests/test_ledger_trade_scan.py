"""An applied fill should leave the active work set for the next one."""

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.strategy import Intent


def test_flush_work_does_not_grow_with_applied_history(tmp_path):
    j = Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")
    try:
        b = Ledger(j)
        key = "0x" + "b" * 32
        with j.tx() as db:
            b.reserve(db, Intent(key, 201, 100, 10, "test"))
        assert b.ingest(dict(kind="status", oid=1, client=key, status="open", leaves=201))

        def work():
            calls = 0

            def count():
                nonlocal calls
                calls += 1
                return 0

            j.db.set_progress_handler(count, 1)
            try:
                b._flush(j.db, 1)
            finally:
                j.db.set_progress_handler(None, 0)
            return calls

        empty = work()
        for tid in range(200):
            assert b.ingest(dict(kind="fill", oid=1, trade=tid, qty=1, price=99,
                                 token="USDC", pnl=0, fee=1))
        assert b.snapshot(j.db)["working"] == [[key, 1, 1, 100]]
        assert work() <= 2 * empty
    finally:
        j.close()
