import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary


@pytest.mark.parametrize("amount", [float("nan"), float("inf"), b"4"])
def test_invalid_evidence_fences_prior_clearance(tmp_path, amount):
    j = Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")
    try:
        b = Ledger(j)
        good = dict(
            b.snapshot(j.db), account=j.account, market="SOL", cut=1,
            complete=True, executions=execution_summary([]),
        )
        assert b.reconcile(1, 5, good, good)
        j.db.execute("UPDATE control SET stopped=0")
        assert not b.ingest(dict(kind="funding", time=1, amount=amount))
        row = j.db.execute(
            "SELECT stopped,epoch,verified_ns,cash FROM control,totals"
        ).fetchone()
        assert tuple(row) == (1, 1, 0, 0)
        assert j.db.execute("SELECT 1 FROM events WHERE kind='dispute'").fetchone()
        assert not b.reconcile(2, 6, dict(good, cut=2), dict(good, cut=2))
        Journal.verify(j.db)
    finally:
        j.close()
