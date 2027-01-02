"""All checks on a retained quote must agree on possible elapsed time."""

from contextlib import closing
from dataclasses import replace
from types import SimpleNamespace

import pytest

from hg_live.gateway import Instrument
from hg_live.health import Clocks, Health, Reference
from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.recovery import Recovery
from hg_live.risk import Budget, Limits
from hg_live.runtime import Shadow
from hg_live.signer import Signer
from hg_live.strategy import Frame, Intent
from hg_live.throttle import Throttle
from hg_live.watchdog import Watchdog

MS = 10**6
NOW = 1000 * MS
INSTRUMENT = Instrument("SOL", 2, 2, 1)
FRAME = Frame("SOL", 1, 8, NOW - 10 * MS, NOW, 1, 1000000, 1000100, 8)
REF = Reference(FRAME.bid, FRAME.ask, NOW, 0)


def sample(elapsed, offset):
    mono = NOW + elapsed * MS
    return Clocks(mono + offset * MS, mono, MS, NOW)


def test_age_from_a_later_check_survives_clock_drift():
    stops = []
    health = Health(INSTRUMENT, 20 * MS, 100 * MS, 1, 1, 100 * MS, stops.append)
    health.observe(FRAME, sample(0, -2), REF)
    # At 3 ms the quote is at least 12 ms old. Later wall readings
    # move back relative to monotonic time in individually permitted steps.
    assert health.check(sample(3, 0), REF) == FRAME
    assert health.check(sample(6, -2), REF) == FRAME
    assert health.check(sample(10, -3), REF) == FRAME
    with pytest.raises(PermissionError, match="old book"):
        health.check(sample(11, -3), REF)
    assert stops == ["old book"] and health.frame is None
    # Explicit reseeding starts a new generation with its own clock bounds.
    fresh = replace(FRAME, epoch=2, received_ns=NOW + 12 * MS)
    assert health.observe(fresh, sample(12, -4), REF) == fresh


@pytest.mark.parametrize("advance", [0, 1, 2, 4 * MS])
def test_new_height_only_extends_expiry_by_exchange_time_advance(advance):
    stops = []
    health = Health(INSTRUMENT, 20 * MS, 10 * MS, 1, 1, NOW, stops.append)
    health.observe(FRAME, sample(0, 0), REF)
    assert health.check(sample(6, -2), REF) == FRAME
    # At 11 ms + 1 ns a stamp advanced by just 1 ns is exactly expired.
    mono = NOW + 11 * MS + 1
    clock = Clocks(mono - 3 * MS, mono, MS, NOW)
    next_frame = replace(
        FRAME, height=9, received_ns=mono, exchange_ns=FRAME.exchange_ns + advance,
    )
    if advance > 1:
        assert health.observe(next_frame, clock, REF) == next_frame
        assert not stops
    else:
        with pytest.raises(PermissionError, match="old book"):
            health.observe(next_frame, clock, REF)
        assert stops == ["old book"] and health.frame is None


@pytest.mark.parametrize("drift", [2, 3])
def test_dispatch_cannot_extend_exchange_age(tmp_path, drift):
    with (
        closing(Journal(tmp_path / "j", "0x" + "1" * 40, "SOL")) as j,
        closing(Throttle(tmp_path / "ip")) as throttle,
        Signer(j, INSTRUMENT, 20000000) as signer,
    ):
        book = Ledger(j)
        owner = Recovery(book)
        snap = dict(
            book.snapshot(j.db), account=j.account, market=j.market,
            complete=True, executions=execution_summary([]), cut=1,
        )
        assert book.reconcile(1, NOW, snap, snap)
        Watchdog(j).scheduled(1000, 7000, 0, True)
        epoch = owner.arm_shadow(NOW, 1000, NOW, NOW)
        throttle.sync(j.account, 100, 0)
        health = Health(INSTRUMENT, 20 * MS, NOW, 1, 1, NOW, j.stop)
        health.observe(FRAME, sample(0, 0), REF)
        # Initially at least 9 ms old. At 11 ms elapsed it must be expired,
        # even though the final sample alone puts its upper age at 19 ms.
        times = iter([sample(3, -1), sample(6, -2), sample(8 + drift, -drift)])
        limits = Limits(10, 10, 20000000, 100, 10, 10, 1, NOW, 100)
        desk = Shadow(
            book, health, limits, signer, throttle, epoch, lambda: (next(times), REF)
        )
        intent = Intent("0x" + "2" * 32, 10, FRAME.bid, NOW + 500 * MS, "mm")
        policy = SimpleNamespace(decide=lambda *_: (intent,))
        budget = Budget(FRAME.bid, 5000000, 1000, 0, 0, 30000000, NOW, 0)
        if drift == 3:
            with pytest.raises(PermissionError, match="old book"):
                desk.run(policy, budget)
            assert health.frame is None
        else:
            assert desk.run(policy, budget)["submitted"] is False
        assert j.db.execute("SELECT stopped FROM control").fetchone()[0] == (drift == 3)
        assert j.db.execute("SELECT state FROM orders").fetchone()[0] == (
            "reserved" if drift == 3 else "unknown"
        )
        assert j.db.execute(
            "SELECT count(*) FROM events WHERE kind='simulated_attempt'"
        ).fetchone()[0] == (drift == 2)
        assert throttle.db.execute("SELECT pending FROM requests").fetchone() == (0,)
