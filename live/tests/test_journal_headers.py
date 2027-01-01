"""A damaged owner row must never look like a new journal."""

import sqlite3

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.recovery import Recovery

ACCOUNT = "0x" + "a" * 40


@pytest.mark.parametrize("lost", ["binding", "control", "both"])
def test_reopen_cannot_rebind_history_or_recycle_a_writer_epoch(tmp_path, lost):
    path = tmp_path / "orders"
    j = Journal(path, ACCOUNT, "SOL")
    try:
        assert Recovery(Ledger(j, position=3)).epoch == 1
        if lost != "control":
            j.db.execute("DELETE FROM binding")
        if lost != "binding":
            j.db.execute("DELETE FROM control")
    finally:
        j.close()

    account = ACCOUNT if lost == "control" else "0x" + "b" * 40
    with pytest.raises(ValueError, match="journal"):
        Journal(path, account, "SOL").close()
    with sqlite3.connect(path) as db:
        assert db.execute("SELECT count(*) FROM events").fetchone() == (2,)
        assert db.execute("SELECT count(*) FROM binding").fetchone() == (int(lost == "control"),)
        assert db.execute("SELECT count(*) FROM control").fetchone() == (int(lost == "binding"),)


def test_empty_journal_keeps_its_scope_across_reopen(tmp_path):
    path = tmp_path / "orders"
    Journal(path, ACCOUNT, "SOL").close()
    with pytest.raises(ValueError, match="scope"):
        Journal(path, ACCOUNT, "BTC")
    Journal(path, ACCOUNT, "SOL").close()
