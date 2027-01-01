"""A concurrent projection change cannot explain two reports for one cut."""

from contextlib import closing

import pytest

from hg_live import ledger
from hg_live.journal import Journal
from hg_live.recovery import Recovery, checkpoint


@pytest.mark.parametrize("revised", [False, True])
def test_concurrent_credit_during_repeat_keeps_source_history(tmp_path, monkeypatch, revised):
    path = tmp_path / "ledger"
    with (
        closing(Journal(path, "0x" + "1" * 40, "SOL")) as first,
        closing(Journal(path, first.account, first.market)) as second,
    ):
        book, writer = ledger.Ledger(first), ledger.Ledger(second)
        original = dict(
            book.snapshot(first.db), account=first.account, market=first.market,
            complete=True, cut=1, executions=ledger.execution_summary([]),
        )
        assert book.reconcile(1, 10, original, original)
        manifest = ledger._manifest

        def credit_during_scan(rows):
            assert writer.ingest(dict(kind="funding", time=2, amount=7))
            return manifest(rows)

        retry = dict(original, cash=7) if revised else original
        with monkeypatch.context() as patch:
            patch.setattr(ledger, "_manifest", credit_during_scan)
            assert not book.reconcile(1, 11, original, retry)

        # Repeating the same payload must not hide a previously missed
        # revision behind the most recent comparison in the journal.
        assert not book.reconcile(1, 12, original, retry)
        checkpoint(book)
        Recovery(book)
        current = dict(original, cash=7, cut=2)
        assert book.reconcile(2, 13, current, current) is not revised
        disputes = first.db.execute("SELECT count(*) FROM events WHERE kind='dispute'")
        assert disputes.fetchone()[0] == int(revised)
