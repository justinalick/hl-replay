"""Recovery must compare every persisted row, including unequal tails."""

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.recovery import Recovery, checkpoint


@pytest.mark.parametrize("damage", ["extra", "lost", "changed", None])
@pytest.mark.parametrize("saved", [False, True])
def test_projection_stream_matches_whole_tables(tmp_path, damage, saved):
    j = Journal(tmp_path / "orders", "0x" + "a" * 40, "SOL")
    try:
        book = Ledger(j)
        for n in range(40):
            assert book.ingest(dict(kind="funding", time=n, amount=n))
        if saved:
            checkpoint(book)
        if damage == "extra":
            j.db.execute("INSERT INTO funds VALUES(40,'{}')")
        elif damage == "lost":
            j.db.execute("DELETE FROM funds WHERE time=39")
        elif damage == "changed":
            j.db.execute("UPDATE funds SET body='{}' WHERE time=24")
        if damage:
            with pytest.raises(ValueError, match="projection"):
                Recovery(book)
        else:
            Recovery(book)
            assert book.snapshot(j.db)["cash"] == sum(range(40))
    finally:
        j.close()
