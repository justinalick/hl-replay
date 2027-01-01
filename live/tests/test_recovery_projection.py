"""The scratch ledger replays mutations without duplicating the event log."""

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.recovery import Recovery, checkpoint
from hg_live.strategy import Intent


@pytest.mark.parametrize("saved", [False, True])
def test_tail_replay_keeps_only_the_real_journal(tmp_path, monkeypatch, saved):
    j = Journal(tmp_path / "account", "0x" + "a" * 40, "SOL")
    try:
        book = Ledger(j)
        order = Intent("0x" + "b" * 32, 10, 1000000, 900, "maker")
        with j.tx() as db:
            book.reserve(db, order)
            book.step(db, order.client, "attempt")
        if saved:
            checkpoint(book)
        assert book.ingest(dict(kind="fill", oid=7, trade=1, qty=3, price=1000000,
                                token="USDC", pnl=0, fee=2))
        assert book.ingest(dict(kind="status", oid=7, client=order.client,
                                status="open", leaves=7))
        write = Journal.write
        writes = []

        def counted(db, kind, event):
            writes.append((db is j.db, kind))
            return write(db, kind, event)

        monkeypatch.setattr(Journal, "write", staticmethod(counted))
        assert Recovery(book).queries()[0]["oid"] == 7
        assert writes == [(True, "stop")]
        assert book.snapshot(j.db)["position"] == 3
        j.db.execute("UPDATE orders SET leaves=8")
        with pytest.raises(ValueError, match="projection"):
            Recovery(book)
    finally:
        j.close()
