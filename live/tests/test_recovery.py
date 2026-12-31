import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.recovery import Recovery, checkpoint
from hg_live.strategy import Intent
from hg_live.watchdog import Watchdog


def test_crash_tail_and_epoch(tmp_path):
    path = tmp_path / "j"
    acct = "0x" + "1" * 40
    j = Journal(path, acct, "SOL")
    b = Ledger(j)
    r = Recovery(b)
    snap = dict(
        account=acct,
        market="SOL",
        position=0,
        cash=0,
        working=[],
        cut=1,
        complete=True,
        executions=execution_summary([]),
    )
    assert b.reconcile(1, 10, snap, snap)
    Watchdog(j).scheduled(1000, 7000, 0, True)
    r.arm_shadow(11, 1000, 10, 1000)
    checkpoint(b)
    a = Intent("0x" + "2" * 32, 10, 1000000, 100, "maker")
    with j.tx() as db:
        b.reserve(db, a)
        b.step(db, a.client, "attempt")
    j.close()
    j = Journal(path, acct, "SOL")
    b = Ledger(j)
    after = Recovery(b)
    assert after.queries()[0]["oid"] == a.client
    with pytest.raises(PermissionError):
        after.arm_shadow(20, 1000, 10, 10)
    with pytest.raises(PermissionError):
        Watchdog(j).beat(r.epoch, 10, 10)
    j.db.execute("UPDATE orders SET leaves=0")
    with pytest.raises(ValueError, match="projection"):
        Recovery(b)
    j.close()


def test_tampered_checkpoint(tmp_path):
    book = Ledger(Journal(tmp_path / "j", "0x" + "1" * 40, "SOL"))
    checkpoint(book)
    book.j.db.execute("UPDATE checkpoint SET payload='{}'")
    with pytest.raises(ValueError, match="integrity"):
        Recovery(book)
    book.j.close()


def test_reconstruct_without_checkpoint_and_detect_false_baseline(tmp_path):
    b = Ledger(Journal(tmp_path / "j", "0x" + "a" * 40, "SOL"), position=5, cash=10)
    assert b.ingest(dict(kind="ledger", tx="1", delta=dict(type="deposit", usdc="1")))
    assert b.ingest(dict(kind="funding", time=1, amount=123))
    Recovery(b)
    b.j.db.execute("UPDATE totals SET cash=0")
    with pytest.raises(ValueError, match="projection"):
        checkpoint(b)
    b.j.close()


@pytest.mark.parametrize("checkpoint_first", [True, False])
@pytest.mark.parametrize("damaged", [1, 50])
def test_recovery_checks_comparison_watermark(tmp_path, checkpoint_first, damaged):
    j = Journal(tmp_path / "j", "0x" + "b" * 40, "SOL")
    try:
        b = Ledger(j)
        if checkpoint_first:
            checkpoint(b)
        snap = {
            "account": j.account,
            "market": "SOL",
            "cut": 7,
            "complete": True,
            "executions": execution_summary([]),
            **b.snapshot(j.db),
        }
        assert b.reconcile(7, 100, snap, snap)
        # A stale comparison must not lower the recorded maximum.
        older = {**snap, "cut": 3}
        assert not b.reconcile(3, 101, older, older)
        if not checkpoint_first:
            checkpoint(b)
        Recovery(b)
        j.db.execute("UPDATE totals SET watermark=?", (damaged,))
        with pytest.raises(ValueError, match="watermark"):
            Recovery(b)
        assert j.db.execute("SELECT stopped FROM control").fetchone()[0]
    finally:
        j.close()


@pytest.mark.parametrize("with_checkpoint", [False, True])
def test_recovery_queries_unbound_executions_once_per_venue_order(tmp_path, with_checkpoint):
    account = "0x" + "1" * 40
    path = tmp_path / "j"
    j = Journal(path, account, "SOL")
    try:
        b = Ledger(j)
        for oid, trade in [(9, 1), (9, 2), (10, 3)]:
            assert b.ingest(dict(
                kind="fill", oid=oid, trade=trade, price=1000000, qty=1,
                token="USDC", pnl=0, fee=1,
            ))
        if with_checkpoint:
            checkpoint(b)
    finally:
        j.close()
    j = Journal(path, account, "SOL")
    try:
        after = Recovery(Ledger(j))
        assert after.queries() == [
            dict(type="orderStatus", user=account, oid=oid) for oid in (9, 10)
        ]
        assert j.db.execute("SELECT stopped FROM control").fetchone()[0]
    finally:
        j.close()
