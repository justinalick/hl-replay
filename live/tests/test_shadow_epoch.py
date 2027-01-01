"""A stale desk cannot publish a decision or revoke its successor."""

from contextlib import closing
from types import SimpleNamespace

import pytest

from hg_live.gateway import Instrument
from hg_live.health import Clocks, Health, Reference
from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.recovery import Recovery
from hg_live.risk import Budget
from hg_live.runtime import Shadow
from hg_live.strategy import Frame
from hg_live.watchdog import Watchdog


def arm(j, cut):
    book = Ledger(j)
    owner = Recovery(book)
    snap = dict(book.snapshot(j.db), account=j.account, market=j.market,
                complete=True, executions=execution_summary([]), cut=cut)
    assert book.reconcile(cut, 100, snap, snap)
    Watchdog(j).scheduled(1000, 7000, 0, True)
    return owner.arm_shadow(101, 1000, 10, 1000)


@pytest.mark.parametrize("when", ["before", "clock", "policy", "exception", "current"])
def test_stale_shadow_cannot_stop_a_new_owner(tmp_path, when):
    path = tmp_path / "j"
    with (
        closing(Journal(path, "0x" + "1" * 40, "SOL")) as old,
        closing(Journal(path, old.account, old.market)) as new,
    ):
        epoch = arm(old, 1)
        instrument = Instrument("SOL", 2, 2, 1)
        health = Health(instrument, 20, 10, 1, 1, 30, old.stop)
        clock = Clocks(1000000000, 102, 1, 100)
        ref = Reference(10, 12, 102, 0)
        health.observe(Frame("SOL", 1, 8, clock.wall, 102, 1, 10, 12, 8), clock, ref)
        calls = []

        def sample():
            if when == "clock":
                arm(new, 2)
                return None, ref
            return clock, ref

        def decide(frame, state):
            calls.append(state)
            if when in ("policy", "exception"):
                arm(new, 2)
            if when in ("exception", "current"):
                raise RuntimeError("policy failed")
            return ()

        desk = Shadow(Ledger(old), health, None, SimpleNamespace(j=old, instrument=instrument),
                      None, epoch, sample)
        if when == "before":
            arm(new, 2)
        budget = Budget(10, 10, 1000, 0, 0, 10, 102, 0)
        error = RuntimeError if when in ("exception", "current") else PermissionError
        with pytest.raises(error):
            desk.run(SimpleNamespace(decide=decide), budget)

        assert bool(calls) == (when not in ("before", "clock"))
        assert not new.db.execute("SELECT 1 FROM events WHERE kind='decision'").fetchone()
        result = new.db.execute(
            "SELECT epoch,stopped,verified_ns FROM control,totals"
        ).fetchone()
        expected = (epoch + 1, 1, 0) if when == "current" else (epoch + 1, 0, 100)
        assert tuple(result) == expected
