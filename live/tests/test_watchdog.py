import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger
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
        cut=1,
    )
    assert b.reconcile(1, 121, snap, snap)
    assert w.report(122, 20) == (True, False)
    assert w.report(141, 20) == (None, None)
    j.close()
