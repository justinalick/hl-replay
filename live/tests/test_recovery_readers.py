"""Lookup keys come from the last committed ledger projection."""

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.recovery import Recovery
from hg_live.strategy import Intent


def test_queries_do_not_take_a_writer_lock(tmp_path):
    j = Journal(tmp_path / "orders", "0x" + "a" * 40, "SOL")
    other = Journal(j.database, j.account, j.market)
    try:
        book, writer = Ledger(j), Ledger(other)
        owner = Recovery(book)
        j.db.execute("PRAGMA busy_timeout=0")
        client = "0x" + "1" * 32
        with other.tx() as db:
            writer.reserve(db, Intent(client, 1, 10_000_000, 100, "maker"))
            assert owner.queries() == []
        assert owner.queries() == [dict(type="orderStatus", user=j.account, oid=client)]
        with j.tx():
            with pytest.raises(RuntimeError, match="transaction"):
                owner.queries()
    finally:
        j.close()
        other.close()
