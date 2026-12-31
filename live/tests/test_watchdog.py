import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.strategy import Intent
from hg_live.watchdog import Watchdog


def test_independent_watcher(tmp_path):
    path = tmp_path / "j"
    acct = "0x" + "a" * 40
    j = Journal(path, acct, "SOL")
    b = Ledger(j)
    other = Journal(path, acct, "SOL")
    w = Watchdog(other)
    w.scheduled(100, 6000, 0, True)
    w.scheduled(200, 9000, 0, False)
    with pytest.raises(ValueError):
        w.scheduled(100, 6400, 10, True)
    j.db.execute("UPDATE control SET stopped=0")
    w.beat(0, 100, 100)
    assert not w.tick(150, 200)
    assert not w.tick(151, 5000)
    with pytest.raises(PermissionError):
        w.beat(0, 152, 10)
    a = Intent("0x" + "2" * 32, 10, 1000000, 999, "mm")
    with j.tx() as db:
        b.reserve(db, a)
    assert w.tick(160, 5100) == (a.client,)
    assert w.report(160, 100) == (None, None)
    assert w.tick(170, 5200) == (a.client,)
    assert j.db.execute("SELECT COUNT(*) FROM sweep").fetchone()[0] == 1
    j.close()
    other.close()


def test_expired_heartbeat_and_clear_vs_flat(tmp_path):
    j = Journal(tmp_path / "watch", "0x" + "1" * 40, "SOL")
    b = Ledger(j, 14, 0)
    w = Watchdog(j)
    w.scheduled(10, 6000, 0, True)
    j.db.execute("UPDATE control SET stopped=0")
    w.beat(0, 100, 20)
    w.tick(120, 11)
    assert j.db.execute("SELECT stopped FROM control").fetchone()[0]
    snap = dict(
        account=j.account,
        market=j.market,
        position=14,
        cash=0,
        working=[],
        complete=True,
        executions=execution_summary([]),
        cut=1,
    )
    assert b.reconcile(1, 121, snap, snap)
    assert w.report(122, 20) == (True, False)
    assert w.report(141, 20) == (None, None)
    j.close()


@pytest.mark.parametrize("trigger", ["beat", "schedule", "tick", "operator"])
def test_stop_requires_post_fence_verification(tmp_path, trigger):
    j = Journal(tmp_path / "j", "0x" + "1" * 40, "SOL")
    b = Ledger(j)
    w = Watchdog(j)
    w.scheduled(10, 6000, 0, True)
    j.db.execute("UPDATE control SET stopped=0")
    w.beat(0, 100, 20)
    snap = dict(
        account=j.account,
        market="SOL",
        complete=True,
        executions=execution_summary([]),
        position=0,
        cash=0,
        working=[],
        cut=1,
    )
    assert b.reconcile(1, 110, snap, snap)
    assert w.report(111, 100) == (True, True)
    if trigger == "beat":
        with pytest.raises(PermissionError):
            w.beat(0, 120, 50)
    elif trigger == "schedule":
        with pytest.raises(PermissionError):
            w.scheduled(6000, 12000, 1, True)
    elif trigger == "tick":
        w.tick(120, 12)
    else:
        j.stop("operator")
    assert tuple(j.db.execute("SELECT epoch,stopped FROM control").fetchone()) == (1, 1)
    assert w.report(121, 100) == (None, None)
    assert tuple(
        j.db.execute("SELECT heartbeat_until,cancel_at FROM protection").fetchone()
    ) == (120, 6000)
    with pytest.raises(PermissionError):
        w.beat(0, 121, 50)
    assert j.db.execute("SELECT epoch FROM control").fetchone()[0] == 1
    newer = dict(snap, cut=2)
    assert b.reconcile(2, 122, newer, newer)
    assert w.report(123, 100) == (True, True)
    j.close()
