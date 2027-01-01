"""A cooperative shutdown cannot leave a reserved writer authorized."""

from contextlib import closing
from types import SimpleNamespace

import pytest

from hg_live.gateway import Instrument
from hg_live.health import Clocks, Health, Reference
from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.recovery import Recovery
from hg_live.risk import Budget, Limits
from hg_live.runtime import Shadow
from hg_live.strategy import Frame, Intent
from hg_live.throttle import Throttle
from hg_live.watchdog import Watchdog


@pytest.mark.parametrize("kind", [KeyboardInterrupt, SystemExit, TimeoutError])
def test_interrupted_attempt_revokes_authority_but_keeps_reservation(tmp_path, kind):
    path = tmp_path / "j"
    now = 10**9
    client = "0x" + "2" * 32
    with (
        closing(Journal(path, "0x" + "1" * 40, "SOL")) as j,
        closing(Throttle(tmp_path / "ip")) as throttle,
    ):
        book = Ledger(j)
        owner = Recovery(book)
        snap = dict(book.snapshot(j.db), account=j.account, market=j.market,
                    complete=True, executions=execution_summary([]), cut=1)
        assert book.reconcile(1, now, snap, snap)
        Watchdog(j).scheduled(1000, 7000, 0, True)
        epoch = owner.arm_shadow(now, 1000, now, now)
        throttle.sync(j.account, 100, 0)
        instrument = Instrument("SOL", 2, 2, 1)
        health = Health(instrument, now, now, 1, 1, now, j.stop)
        clock, ref = Clocks(now, now, 1, now), Reference(1000000, 1000100, now, 0)
        health.observe(Frame("SOL", 1, 8, now, now, 1, ref.bid, ref.ask, 8), clock, ref)
        intent = Intent(client, 10, ref.bid, now + now // 2, "mm")
        error = kind("interrupted")

        def interrupt(*args):
            raise error

        signer = SimpleNamespace(j=j, instrument=instrument, generation=1, rehearse=interrupt)
        limits = Limits(10, 10, 20000000, 100, 10, 10, 1, now, 100)
        desk = Shadow(book, health, limits, signer, throttle, epoch, lambda: (clock, ref))
        budget = Budget(ref.bid, 5000000, 1000, 0, 0, 30000000, now, 0)
        with pytest.raises(kind) as caught:
            desk.run(SimpleNamespace(decide=lambda *_: (intent,)), budget)
        assert caught.value is error
        assert throttle.db.execute("SELECT pending FROM requests").fetchone() == (0,)
        assert tuple(j.db.execute("SELECT epoch,stopped FROM control").fetchone()) == (epoch + 1, 1)
        assert health.frame is None

    with closing(Journal(path, j.account, j.market)) as reopened:
        assert Recovery(Ledger(reopened)).queries()[0]["oid"] == client
