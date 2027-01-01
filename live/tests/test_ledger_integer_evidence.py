"""Normalized evidence must use signed integer lots, including terminal reports."""

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.strategy import Intent


@pytest.mark.parametrize("leaves", [True, 1.0, -1.0])
@pytest.mark.parametrize("status", ["canceled", "rejected"])
def test_malformed_terminal_size_retains_the_reservation(tmp_path, leaves, status):
    j = Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")
    try:
        book = Ledger(j)
        key = "0x" + "b" * 32
        with j.tx() as db:
            book.reserve(db, Intent(key, int(leaves), 100, 10, "test"))
        event = dict(kind="status", client=key, oid=1, leaves=leaves, status=status)
        assert not book.ingest(event)
        assert book.snapshot(j.db)["working"] == [[key, None, int(leaves), 100]]
        assert j.db.execute("SELECT 1 FROM events WHERE kind='dispute'").fetchone()
    finally:
        j.close()


@pytest.mark.parametrize("position", [True, False, 1.0, -1.0, 0.0, 1, -1, 0])
def test_balance_requires_integer_lots(tmp_path, position):
    j = Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")
    try:
        book = Ledger(j, position=int(position))
        assert book.ingest(dict(kind="balance", position=position)) is (type(position) is int)
    finally:
        j.close()
