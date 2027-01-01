"""Reject out-of-transaction writes before changing persistent state."""

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.strategy import Intent


@pytest.mark.parametrize("operation", ["reserve", "step", "changed", "credit", "fence"])
def test_projection_mutations_require_a_transaction(tmp_path, operation):
    j = Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")
    try:
        b = Ledger(j)
        order = Intent("0x" + "f" * 32, 10, 1000000, 100, "maker")
        if operation == "step":
            with j.tx() as db:
                b.reserve(db, order)

        def mutate(db):
            if operation == "reserve":
                b.reserve(db, order)
            elif operation == "step":
                b.step(db, order.client, "attempt")
            elif operation == "changed":
                b.changed(db)
            elif operation == "credit":
                b.credit(db, 2, 100)
            else:
                j.fence(db, "stop")

        before = list(j.db.iterdump())
        with pytest.raises(RuntimeError, match="transaction"):
            mutate(j.db)
        assert list(j.db.iterdump()) == before
        with j.tx() as db:
            mutate(db)
        assert list(j.db.iterdump()) != before
    finally:
        j.close()
