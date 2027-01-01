"""A checkpoint that detects divergent state must revoke the writer."""

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.recovery import Recovery, checkpoint
from hg_live.watchdog import Watchdog


@pytest.mark.parametrize("damage", ["cash", "checkpoint", "event"])
def test_checkpoint_integrity_failure_commits_a_stop(tmp_path, damage):
    j = Journal(tmp_path / "j", "0x" + "e" * 40, "SOL")
    try:
        book = Ledger(j, cash=10)
        owner = Recovery(book)
        snap = dict(account=j.account, market=j.market, complete=True, cut=1,
                    executions=execution_summary([]), **book.snapshot(j.db))
        assert book.reconcile(1, 10, snap, snap)
        Watchdog(j).scheduled(1000, 7000, 0, True)
        epoch = owner.arm_shadow(11, 1000, 10, 100)
        seq = checkpoint(book)
        read = "SELECT stopped,epoch,verified_ns FROM control,totals"
        assert tuple(j.db.execute(read).fetchone()) == (0, epoch, 10)
        if damage == "cash":
            j.db.execute("UPDATE totals SET cash=11")
        elif damage == "checkpoint":
            j.db.execute("UPDATE checkpoint SET payload='{}'")
        else:
            j.db.execute("UPDATE events SET body='{}' WHERE seq=1")
        with pytest.raises(ValueError):
            checkpoint(book)
        assert tuple(j.db.execute(read).fetchone()) == (1, epoch + 1, 0)
        assert j.db.execute("SELECT seq FROM checkpoint").fetchone()[0] == seq
        with pytest.raises(PermissionError):
            Watchdog(j).beat(epoch, 12, 100)
    finally:
        j.close()
