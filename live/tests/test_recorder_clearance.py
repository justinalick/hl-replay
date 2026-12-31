import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.recovery import Recovery
from hg_live.status import status
from hg_live.watchdog import Watchdog


@pytest.mark.parametrize("already_armed", [False, True])
def test_unprojected_recorder_evidence_prevents_flat_clearance(tmp_path, already_armed):
    j = Journal(tmp_path / "journal", "0x" + "1" * 40, "SOL")
    try:
        book = Ledger(j)
        recovery = Recovery(book)
        watcher = Watchdog(j)
        watcher.scheduled(1000, 7000, 0, True)
        snap = dict(
            account=j.account,
            market=j.market,
            complete=True,
            executions=execution_summary([]),
            cut=1,
            **book.snapshot(j.db),
        )
        if already_armed:
            assert book.reconcile(1, 10, snap, snap)
            recovery.arm_shadow(11, 1000, 100, 100)
        j.append("private", dict(kind="balance", position=8))
        assert status(j.db)["local_position_lots"] is None
        assert watcher.report(12, 100) == (None, None)
        assert j.db.execute("SELECT stopped FROM control").fetchone()[0]
        newer = dict(snap, cut=2)
        assert not book.reconcile(2, 13, newer, newer)
        with pytest.raises(PermissionError):
            recovery.arm_shadow(14, 1000, 100, 100)
    finally:
        j.close()
