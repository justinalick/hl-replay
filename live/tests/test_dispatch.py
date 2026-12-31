import pytest

from hg_live.gateway import Instrument
from hg_live.health import Clocks, Health, Reference
from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.recovery import Recovery
from hg_live.risk import Budget, Limits
from hg_live.runtime import Shadow, emergency
from hg_live.signer import Signer
from hg_live.strategy import Frame, Intent
from hg_live.throttle import Throttle
from hg_live.watchdog import Watchdog

SECOND = 10**9
ACCOUNT = "0x" + "a" * 40


@pytest.mark.parametrize("mode", ["clip", "shortened", "rotation", "late", "uncertain"])
def test_dispatch_at_commit(tmp_path, mode):
    j = Journal(tmp_path / "j", ACCOUNT, "SOL")
    b = Ledger(j)
    r = Recovery(b)
    snap = dict(
        market="SOL",
        account=ACCOUNT,
        complete=True,
        executions=execution_summary([]),
        working=[],
        cash=0,
        position=0,
        cut=1,
    )
    assert b.reconcile(1, SECOND, snap, snap)
    w = Watchdog(j)
    w.scheduled(1000, 6000 if mode == "clip" else 12000, 0, True)
    epoch = r.arm_shadow(SECOND, 1000, SECOND, 10 * SECOND)
    instrument = Instrument("SOL", 2, 2, 1)
    t = Throttle(tmp_path / "ip")
    t.sync(ACCOUNT, 100, 0)
    h = Health(instrument, 10 * SECOND, 10 * SECOND, 100, 10, 10 * SECOND, j.stop)
    frame = Frame("SOL", 1, 4, SECOND, SECOND, 1, 1000000, 1000100, 4)
    ref = Reference(frame.bid, frame.ask, SECOND, 0)
    clock = Clocks(SECOND, SECOND, 1, SECOND)
    h.observe(frame, clock, ref)
    limit = Limits(10, 10, 20000000, 100, 10, 10, 1, 10 * SECOND, 100)
    budget = Budget(1000000, 5000000, 1000, 0, 0, 30000000, SECOND, 0)
    signed = []

    def sample():
        if signed:
            if mode == "late" and j.db.in_transaction:
                return Clocks(7 * SECOND, 7 * SECOND, 1, SECOND), ref
            if mode == "uncertain":
                return Clocks(5 * SECOND, 5 * SECOND, SECOND, SECOND), ref
        return clock, ref

    class Maker:
        def decide(self, frame, state):
            return (Intent("0x" + "3" * 32, 10, frame.bid, 7 * SECOND, "mm"),)

    class Worker(Signer):
        def rehearse(self, *args):
            result = super().rehearse(*args)
            signed.append(result)
            if mode == "shortened":
                w.scheduled(1000, 6000, 1, True)
            elif mode == "rotation":
                self.rotate()
            return result

    try:
        with Worker(j, instrument, 20000000) as signer:
            desk = Shadow(b, h, limit, signer, t, epoch, sample)
            if mode == "clip":
                receipt = desk.run(Maker(), budget)["receipt"]
                assert 1000 < receipt["expiry"] <= 5000
            else:
                with pytest.raises(PermissionError):
                    desk.run(Maker(), budget)
                assert (
                    signed and j.db.execute("SELECT stopped FROM control").fetchone()[0]
                )
                assert not j.db.execute(
                    "SELECT 1 FROM events WHERE kind='simulated_attempt'"
                ).fetchone()
                assert b.snapshot(j.db)["working"][0][2] == 10
    finally:
        t.close()
        j.close()


def test_emergency_rejects_another_journal_for_same_account(tmp_path):
    from types import SimpleNamespace

    j = Journal(tmp_path / "j", ACCOUNT, "SOL")
    other = Journal(tmp_path / "other", ACCOUNT, "SOL")
    b = Ledger(j)
    Ledger(other)
    j.db.execute("UPDATE control SET stopped=0")
    with pytest.raises(ValueError, match="scope"):
        emergency(b, Watchdog(other), SimpleNamespace(j=j), None, 100, 200)
    assert j.db.execute("SELECT stopped FROM control").fetchone()[0]
    assert emergency(b, Watchdog(j), SimpleNamespace(j=j), None, 100, 200) is None
    j.close()
    other.close()
