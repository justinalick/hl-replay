"""A newer watermark must not hide revisions to earlier evidence."""

from contextlib import closing

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.recovery import Recovery, checkpoint


@pytest.mark.parametrize("revision", ["oms", "venue", None])
def test_repeated_cut_after_watermark_advance(tmp_path, revision):
    with closing(Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")) as j:
        book = Ledger(j)
        first = dict(
            position=0, cash=0, working=[], account=j.account, market=j.market,
            complete=True, cut=1, executions=execution_summary([]),
        )
        assert book.reconcile(1, 10, first, first)
        assert book.ingest(dict(kind="funding", time=2, amount=7))
        second = dict(first, cash=7, cut=2)
        assert book.reconcile(2, 11, second, second)
        checkpoint(book)
        Recovery(book)

        changed = dict(first, cash=7)
        oms = changed if revision == "oms" else first
        venue = changed if revision == "venue" else first
        assert not book.reconcile(1, 12, oms, venue)
        assert tuple(j.db.execute("SELECT watermark,verified_ns FROM totals").fetchone()) == (2, 0)
        latest = dict(second, cut=3)
        assert book.reconcile(3, 13, latest, latest) is (revision is None)
        disputed = j.db.execute("SELECT 1 FROM events WHERE kind='dispute'").fetchone()
        assert bool(disputed) is (revision is not None)
