"""A delayed restart must not adopt another owner's fencing epoch."""

import pytest

from hg_live import recovery
from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.watchdog import Watchdog


def test_interleaved_restart_cannot_reset_new_owner(tmp_path, monkeypatch):
    path = tmp_path / "journal"
    first = Journal(path, "0x" + "b" * 40, "SOL")
    second = Journal(path, first.account, first.market)
    old, new = Ledger(first), Ledger(second)

    def interleave(journal):
        if journal is first:
            # The first restart has committed its stop. A second connection
            # now completes a restart, a fresh comparison and authorization.
            owner = recovery.Recovery(new)
            snap = {
                **new.snapshot(second.db),
                "market": second.market,
                "account": second.account,
                "complete": True,
                "cut": 1,
                "executions": execution_summary([]),
            }
            assert new.reconcile(1, 100, snap, snap)
            Watchdog(second).scheduled(1000, 7000, 0, True)
            owner.arm_shadow(110, 1000, 100, 500)
        return Watchdog(journal)

    monkeypatch.setattr(recovery, "Watchdog", interleave)
    try:
        with pytest.raises(PermissionError, match="superseded"):
            recovery.Recovery(old)
        assert tuple(
            second.db.execute(
                "SELECT stopped,heartbeat_until,cancel_at,verified_ns FROM control,protection,totals"
            ).fetchone()
        ) == (0, 610, 7000, 100)
    finally:
        first.close()
        second.close()
