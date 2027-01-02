"""Searching for an earlier cut should skip unrelated journal traffic."""

from contextlib import closing

from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary


def test_stale_cut_lookup_skips_raw_journal_rows(tmp_path):
    with closing(Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")) as j:
        book = Ledger(j)
        first = dict(
            position=0, cash=0, working=[], account=j.account, market=j.market,
            complete=True, cut=1, executions=execution_summary([]),
        )
        assert book.reconcile(1, 1, first, first)
        with j.tx() as db:
            for i in range(5000):
                j.write(db, "raw", {"i": i})
        steps = []

        def count():
            steps.append(1)
            return 0

        j.db.set_progress_handler(count, 1000)
        try:
            assert not book.reconcile(1, 2, first, first)
        finally:
            j.db.set_progress_handler(None, 0)
        assert len(steps) < 5
        next_cut = dict(first, cut=2)
        assert book.reconcile(2, 3, next_cut, next_cut)
