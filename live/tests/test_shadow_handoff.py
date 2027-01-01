from types import SimpleNamespace

import pytest

from hg_live.gateway import Instrument
from hg_live.health import Clocks, Health, Reference
from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.recovery import Recovery
from hg_live.risk import Budget
from hg_live.runtime import Shadow
from hg_live.strategy import Frame, Intent
from hg_live.watchdog import Watchdog


def arm(book, cut):
    owner = Recovery(book)
    j = book.j
    snap = dict(
        **book.snapshot(j.db), account=j.account, market=j.market,
        cut=cut, complete=True, executions=execution_summary([]),
    )
    assert book.reconcile(cut, 100, snap, snap)
    Watchdog(j).scheduled(1000, 7000, 0, True)
    return owner.arm_shadow(110, 1000, 100, 500)


@pytest.mark.parametrize("when", ["before", "clock", "policy", "error", "current"])
def test_shadow_failure_belongs_to_its_writer(tmp_path, when):
    j = Journal(tmp_path / "journal", "0x" + "1" * 40, "SOL")
    other = Journal(tmp_path / "journal", j.account, j.market)
    try:
        old, new = Ledger(j), Ledger(other)
        epoch = arm(old, 1)
        instrument = Instrument("SOL", 2, 2, 1)
        health = Health(instrument, 20, 10, 1, 1, 30, j.stop)
        frame = Frame("SOL", 1, 8, 90, 100, 1, 10, 12, 8)
        clock, ref = Clocks(100, 100, 1, 99), Reference(10, 12, 100, 0)
        health.observe(frame, clock, ref)

        def sample():
            if when == "clock":
                arm(new, 2)
                return clock, None
            return clock, ref

        def decide(frame, state):
            if when in ("policy", "error"):
                arm(new, 2)
            if when in ("error", "current"):
                raise PermissionError("policy failed")
            return (Intent("0x" + "3" * 32, 0, 0, 200, "mm", "cancel"),)

        if when == "before":
            arm(new, 2)
        signer = SimpleNamespace(j=j, instrument=instrument)
        desk = Shadow(old, health, None, signer, None, epoch, sample)
        with pytest.raises(PermissionError):
            desk.run(SimpleNamespace(decide=decide), Budget(10, 1, 1, 0, 0, 1, 100, 0))
        assert health.frame is None
        assert not j.db.execute("SELECT 1 FROM events WHERE kind='decision'").fetchone()
        state = other.db.execute(
            "SELECT epoch,stopped,verified_ns FROM control,totals"
        ).fetchone()
        expected = (1, 0) if when == "current" else (0, 100)
        assert tuple(state) == (epoch + 1, *expected)
    finally:
        other.close()
        j.close()
