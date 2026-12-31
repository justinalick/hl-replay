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


@pytest.mark.parametrize("stale", [True, False])
def test_shadow_only(tmp_path, stale):
    now = 1000000000
    j = Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")
    b = Ledger(j)
    r = Recovery(b)
    snap = dict(
        market="SOL",
        account=j.account,
        complete=True,
        executions=execution_summary([]),
        working=[],
        cash=0,
        position=0,
        cut=1,
    )
    assert b.reconcile(1, now, snap, snap)
    Watchdog(j).scheduled(1000, 7000, 0, True)
    epoch = r.arm_shadow(now, 1000, now, now)
    instrument = Instrument("SOL", 2, 2, 1)
    s = Signer(j, instrument, 20000000)
    t = Throttle(tmp_path / "ip")
    t.sync(j.account, 100, 0)
    try:
        h = Health(instrument, now, now, 100, 10, now, j.stop)
        f = Frame("SOL", 1, 4, now, now, 1, 1000000, 1000100, 4)
        ref = Reference(f.bid, f.ask, now, 0)
        c = Clocks(now, now, 1, now)
        h.observe(f, c, ref)
        times = iter(
            [
                (c, ref),
                (c, ref),
                (Clocks(2 * now, 2 * now, 1, now), ref) if stale else (c, ref),
            ]
        )
        desk = Shadow(
            b,
            h,
            Limits(10, 10, 20000000, 100, 10, 10, 1, now, 100),
            s,
            t,
            epoch,
            lambda: next(times),
        )

        class Maker:
            def decide(self, frame, state):
                return (Intent("0x" + "2" * 32, 10, frame.bid, now + 500000000, "mm"),)

        budget = Budget(1000000, 5000000, 1000, 0, 0, 30000000, now, 0)
        if stale:
            with pytest.raises(PermissionError):
                desk.run(Maker(), budget)
            assert j.db.execute("SELECT stopped FROM control").fetchone()[0]
            assert not j.db.execute(
                "SELECT 1 FROM events WHERE kind='simulated_attempt'"
            ).fetchone()
        else:
            receipt = desk.run(Maker(), budget)
            assert receipt["submitted"] is False
            assert j.db.execute("SELECT state FROM orders").fetchone()[0] == "unknown"
        assert t.db.execute("SELECT sum(pending) FROM requests").fetchone()[0] == 0
        assert emergency(b, Watchdog(j), s, t, 2 * now + 10, 2000)["submitted"] is False
        assert (
            j.db.execute("SELECT state FROM orders").fetchone()[0] == "cancel_pending"
        )
        assert Recovery(b).queries()
    finally:
        s.close()
        t.close()
        j.close()


def test_no_exchange_endpoint_or_live_override():
    import ast
    from pathlib import Path

    import hg_live

    root = Path(hg_live.__file__).parent
    for path in root.glob("*.py"):
        source = path.read_text()
        assert "/exchange" not in source
        for node in ast.walk(ast.parse(source)):
            if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute):
                assert node.func.attr not in {"post", "put", "sendall", "getenv"}


def test_failed_cancel_rehearsals_release_only_their_slots(tmp_path):
    from types import SimpleNamespace

    j = Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")
    b = Ledger(j)
    w = Watchdog(j)
    with j.tx() as db:
        b.reserve(db, Intent("0x" + "1" * 32, 10, 1000000, 200, "mm"))
    t = Throttle(tmp_path / "ip", slots=2, cancel_slots=1)
    t.sync(j.account, 100, 0)
    t.charge(j.account, "uncertain", 10, "order", 1)

    def fail(*args):
        raise TimeoutError("signing worker")

    signer = SimpleNamespace(j=j, rehearse=fail, generation=1)
    for stamp in (11, 12, 13):
        with pytest.raises(TimeoutError):
            emergency(b, w, signer, t, stamp, stamp)
        assert t.db.execute("SELECT id FROM requests WHERE pending=1").fetchall() == [
            ("uncertain",)
        ]
    assert t.db.execute("SELECT used FROM quota").fetchone() == (4,)
    assert t.db.execute("SELECT sum(weight) FROM requests").fetchone() == (4,)
    assert b.snapshot(j.db)["working"][0][2] == 10
    t.close()
    j.close()
