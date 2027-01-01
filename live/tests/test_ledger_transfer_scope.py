"""The unobserved end of a transfer is still required to be an address."""

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.recovery import Recovery


@pytest.mark.parametrize("incoming", [True, False])
@pytest.mark.parametrize("peer", ["", "0x1234", "0x" + "G" * 40, "0x" + "B" * 40])
def test_transfer_requires_two_valid_endpoints(tmp_path, incoming, peer):
    j = Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")
    try:
        book = Ledger(j, cash=20)
        source, dest = (peer, j.account) if incoming else (j.account, peer)
        delta = dict(
            type="subAccountTransfer", user=source,
            destination=dest, usdc="0.00000005",
        )
        event = dict(kind="ledger", tx="move", delta=delta)
        valid = peer == "0x" + "B" * 40
        assert book.ingest(event) is valid
        if valid:
            assert book.ingest(event)
            Recovery(book)
            assert book.snapshot(j.db)["cash"] == (25 if incoming else 15)
        else:
            assert book.snapshot(j.db)["cash"] == 20
            assert not j.db.execute("SELECT 1 FROM movements").fetchone()
            assert j.db.execute("SELECT 1 FROM events WHERE kind='dispute'").fetchone()
    finally:
        j.close()
