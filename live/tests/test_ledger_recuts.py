"""A repeated cut belongs to the prior comparison, even after new activity."""

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.recovery import Recovery, checkpoint


@pytest.mark.parametrize("revised", [False, True])
@pytest.mark.parametrize("restart", [False, True])
def test_compare_repeated_watermark_against_original_views(tmp_path, revised, restart):
    account = "0x" + "a" * 40
    path = tmp_path / "db"
    j = Journal(path, account, "SOL")
    try:
        b = Ledger(j)
        before = dict(
            position=0, cash=0, working=[], executions=execution_summary([]),
            account=account, market="SOL", complete=True, cut=8,
        )
        assert b.reconcile(8, 10, before, before)
        assert b.ingest(dict(kind="funding", time=9, amount=7))
        if restart:
            checkpoint(b)
            j.close()
            j = Journal(path, account, "SOL")
            b = Ledger(j)
            Recovery(b)
        # A stale comparison can intervene without changing the highest cut.
        assert not b.reconcile(7, 11, dict(before, cut=7), dict(before, cut=7))
        repeat = dict(before, cash=7) if revised else before
        assert not b.reconcile(8, 12, repeat, repeat)
        assert j.db.execute("SELECT verified_ns FROM totals").fetchone()[0] == 0
        disputed = j.db.execute("SELECT 1 FROM events WHERE kind='dispute'").fetchone()
        assert bool(disputed) is revised
        fresh = dict(before, cash=7, cut=9)
        assert b.reconcile(9, 13, fresh, fresh) is not revised
    finally:
        j.close()


def test_missing_comparison_revokes_clearance(tmp_path):
    j = Journal(tmp_path / "db", "0x" + "a" * 40, "SOL")
    try:
        book = Ledger(j)
        j.db.execute("UPDATE control SET stopped=0")
        j.db.execute("UPDATE totals SET watermark=8,verified_ns=1")
        with pytest.raises(ValueError, match="missing comparison"):
            book.reconcile(8, 10, {}, {})
        assert tuple(j.db.execute(
            "SELECT stopped,verified_ns FROM control,totals"
        ).fetchone()) == (1, 0)
    finally:
        j.close()
