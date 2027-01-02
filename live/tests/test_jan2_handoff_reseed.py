"""A delayed Shadow failure must not invalidate a reseeded market reader."""

from contextlib import closing
from dataclasses import replace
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


@pytest.mark.parametrize("when", ["before", "clock", "policy", "interrupt", "current"])
def test_reseeded_reader_survives_old_writer_failure(tmp_path, when):
    with closing(Journal(tmp_path / "j", "0x" + "1" * 40, "SOL")) as j:
        book = Ledger(j)
        instrument = Instrument("SOL", 2, 2, 1)
        health = Health(instrument, 20, 10, 1, 1, 30, j.stop)
        clock, ref = Clocks(1000000000, 102, 1, 100), Reference(10, 12, 102, 0)
        frame = Frame("SOL", 7, 8, clock.wall, 102, 1, 10, 12, 8)
        fresh = replace(frame, epoch=8, height=9, verified=9)
        budget = Budget(10, 10, 1000, 0, 0, 10, 102, 0)
        signer = SimpleNamespace(j=j, instrument=instrument)

        def arm(cut, sample):
            owner = Recovery(book)
            snap = dict(
                book.snapshot(j.db), account=j.account, market=j.market,
                complete=True, executions=execution_summary([]), cut=cut,
            )
            assert book.reconcile(cut, 100, snap, snap)
            Watchdog(j).scheduled(1000, 7000, 0, True)
            epoch = owner.arm_shadow(101, 1000, 10, 1000)
            return Shadow(book, health, None, signer, None, epoch, sample)

        def restart():
            nonlocal successor
            with pytest.raises(PermissionError, match="reset"):
                health.fail("reset")
            health.observe(fresh, clock, ref)
            successor = arm(2, lambda: (clock, ref))

        def sample():
            if when == "clock":
                restart()
            return clock, ref

        def policy(*_):
            if when in ("policy", "interrupt"):
                restart()
            if when in ("interrupt", "current"):
                raise KeyboardInterrupt
            return ()

        successor = None
        health.observe(frame, clock, ref)
        old = arm(1, sample)
        if when == "before":
            restart()
        error = KeyboardInterrupt if when in ("interrupt", "current") else PermissionError
        with pytest.raises(error):
            old.run(SimpleNamespace(decide=policy), budget)
        assert not j.db.execute("SELECT 1 FROM events WHERE kind='decision'").fetchone()
        if when == "current":
            assert health.frame is None
            assert j.db.execute("SELECT stopped FROM control").fetchone()[0] == 1
            return
        assert health.frame == fresh
        assert successor.run(SimpleNamespace(decide=lambda *_: ()), budget) is None
        assert j.db.execute("SELECT count(*) FROM events WHERE kind='decision'").fetchone()[0] == 1
        assert tuple(j.db.execute(
            "SELECT epoch,stopped,verified_ns FROM control,totals"
        ).fetchone()) == (successor.epoch, 0, 100)
