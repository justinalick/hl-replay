"""An account snapshot must describe one side of a concurrent fill."""

from contextlib import closing

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.strategy import Intent


@pytest.mark.parametrize("quantity", [1, 2])
def test_autocommit_snapshot_during_fill(tmp_path, quantity):
    path = tmp_path / "journal"
    with (
        closing(Journal(path, "0x" + "a" * 40, "SOL")) as reader,
        closing(Journal(path, reader.account, reader.market)) as writer,
    ):
        book, other = Ledger(reader), Ledger(writer)
        client = "0x" + "b" * 32
        with writer.tx() as db:
            other.reserve(db, Intent(client, 2, 100, 10, "maker"))
        assert other.ingest(dict(kind="status", client=client, oid=1, status="open", leaves=2))
        before = dict(position=0, cash=0, working=[[client, 1, 2, 100]])
        after = dict(
            position=quantity,
            cash=-5,
            working=[[client, 1, 1, 100]] if quantity == 1 else [],
        )
        assert book.snapshot(reader.db) == before
        applied = []

        def fill_at_orders_read(sql):
            if "orders" in sql.lower() and not applied:
                applied.append(other.ingest(dict(
                    kind="fill", oid=1, trade=1, qty=quantity, price=100,
                    token="USDC", pnl=0, fee=5,
                )))

        reader.db.set_trace_callback(fill_at_orders_read)
        try:
            observed = book.snapshot(reader.db)
        finally:
            reader.db.set_trace_callback(None)
        assert applied == [True]
        assert not reader.db.in_transaction
        assert book.snapshot(reader.db) == after
        assert observed in (before, after)
