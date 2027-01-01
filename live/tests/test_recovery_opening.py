"""Recovery cannot treat a rebuilt totals row as the account's opening."""

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.recovery import Recovery, checkpoint
from hg_live.status import status


@pytest.mark.parametrize("saved", [False, True])
@pytest.mark.parametrize("lost", [False, True])
def test_reopened_ledger_has_one_opening(tmp_path, saved, lost):
    path = tmp_path / "account"
    account = "0x" + "1" * 40
    j = Journal(path, account, "SOL")
    try:
        # Earlier metadata is valid and does not define the opening.
        j.stop("boot")
        book = Ledger(j, position=7, cash=123)
        if saved:
            checkpoint(book)
        if lost:
            j.db.execute("DELETE FROM totals")
    finally:
        j.close()

    j = Journal(path, account, "SOL")
    try:
        book = Ledger(j)
        if lost:
            for check in (lambda: Recovery(book), lambda: status(j.db), lambda: checkpoint(book)):
                with pytest.raises(ValueError, match="opening"):
                    check()
            assert j.db.execute("SELECT stopped FROM control").fetchone()[0]
        else:
            Recovery(book)
            assert status(j.db)["local_position_lots"] == 7
            assert book.snapshot(j.db)["cash"] == 123
            checkpoint(book)
    finally:
        j.close()
