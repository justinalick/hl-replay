"""A delayed writer can finish constructing its desk after the handoff."""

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


@pytest.mark.parametrize("late", [False, True])
@pytest.mark.parametrize("successor_first", [False, True])
def test_active_successor_keeps_reader(tmp_path, late, successor_first):
    with closing(Journal(tmp_path / "j", "0x" + "1" * 40, "SOL")) as j:
        book = Ledger(j)
        instrument = Instrument("SOL", 2, 2, 1)
        health = Health(instrument, 20, 10, 1, 1, 30, j.stop)
        clock, ref = Clocks(1000000000, 102, 1, 100), Reference(10, 12, 102, 0)
        frame = Frame("SOL", 7, 8, clock.wall, 102, 1, 10, 12, 8)
        budget = Budget(10, 10, 1000, 0, 0, 10, 102, 0)
        signer = SimpleNamespace(j=j, instrument=instrument)
        idle = SimpleNamespace(decide=lambda *_: ())

        def arm(cut):
            owner = Recovery(book)
            snap = dict(
                book.snapshot(j.db), account=j.account, market=j.market,
                complete=True, executions=execution_summary([]), cut=cut,
            )
            assert book.reconcile(cut, 100, snap, snap)
            Watchdog(j).scheduled(1000, 7000, 0, True)
            return owner.arm_shadow(101, 1000, 10, 1000)

        def desk(epoch):
            return Shadow(book, health, None, signer, None, epoch, lambda: (clock, ref))

        previous = arm(1)
        old = None if late else desk(previous)
        if old is not None:
            health.observe(frame, clock, ref)
            assert old.run(idle, budget) is None
        current = desk(arm(2))
        if late:
            health.observe(frame, clock, ref)
        if successor_first:
            assert current.run(idle, budget) is None
        if late:
            old = desk(previous)
        with pytest.raises(PermissionError, match="superseded writer"):
            old.run(idle, budget)
        assert health.frame == frame
        assert current.run(idle, budget) is None
        assert j.db.execute("SELECT stopped FROM control").fetchone()[0] == 0
        count = j.db.execute("SELECT count(*) FROM events WHERE kind='decision'").fetchone()[0]
        assert count == 1 + int(not late) + int(successor_first)


def test_current_clock_failure_clears_reader_reused_from_another_journal(tmp_path):
    instrument = Instrument("SOL", 2, 2, 1)
    health = Health(instrument, 20, 10, 1, 1, 30, lambda reason: None)
    clock, ref = Clocks(1000000000, 102, 1, 100), Reference(10, 12, 102, 0)
    frame = Frame("SOL", 7, 8, clock.wall, 102, 1, 10, 12, 8)
    health.observe(frame, clock, ref)
    idle = SimpleNamespace(decide=lambda *_: ())
    budget = Budget(10, 10, 1000, 0, 0, 10, 102, 0)

    def interrupted():
        raise TimeoutError("clock")

    for first in (True, False):
        with closing(Journal(tmp_path / str(first), "0x" + "1" * 40, "SOL")) as j:
            book = Ledger(j)
            if first:
                j.stop("advance epoch")
            owner = Recovery(book)
            snap = dict(
                book.snapshot(j.db), account=j.account, market=j.market,
                complete=True, executions=execution_summary([]), cut=1,
            )
            assert book.reconcile(1, 100, snap, snap)
            Watchdog(j).scheduled(1000, 7000, 0, True)
            epoch = owner.arm_shadow(101, 1000, 10, 1000)
            signer = SimpleNamespace(j=j, instrument=instrument)
            sample = (lambda: (clock, ref)) if first else interrupted
            desk = Shadow(book, health, None, signer, None, epoch, sample)
            if first:
                assert desk.run(idle, budget) is None
                assert health.frame == frame
            else:
                with pytest.raises(TimeoutError, match="clock"):
                    desk.run(idle, budget)
                assert health.frame is None
                assert j.db.execute("SELECT stopped FROM control").fetchone()[0] == 1
