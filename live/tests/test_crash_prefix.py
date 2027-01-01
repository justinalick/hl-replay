"""Process death on either side of real SQLite WAL commits, without cleanup."""

import multiprocessing
import os

import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger, execution_summary
from hg_live.recovery import Recovery, checkpoint
from hg_live.strategy import Intent
from hg_live.watchdog import Watchdog

ACCOUNT = "0x" + "1" * 40
CLIENT = "0x" + "2" * 32
ORDER = Intent(CLIENT, 10, 1_000_000, 900, "maker")
FIRST = dict(
    kind="fill", oid=42, trade=1, qty=3, price=999_999, token="USDC", pnl=0, fee=5
)
ACK = dict(kind="status", oid=42, client=CLIENT, status="open", leaves=7)
SECOND = dict(FIRST, trade=2, qty=2, fee=-1)
CANCEL = dict(ACK, status="canceled", leaves=5)
FUNDING = dict(kind="funding", time=7, amount=-3)
STEPS = ("reserve", FIRST, ACK, "checkpoint", SECOND, CANCEL, FUNDING)

# Independent balances and reservations after each committed prefix.
# A trade preceding the binding ack credits the position immediately but
# cannot release any of the ten reserved lots until the client is known.
# (position, cash, order state, filled, leaves, unresolved lookup keys)
PREFIX = (
    (0, 100, None, 0, 0, []),
    (0, 100, "unknown", 0, 10, [CLIENT]),
    (3, 95, "unknown", 0, 10, [42, CLIENT]),
    (3, 95, "open", 3, 7, [42]),
    (3, 95, "open", 3, 7, [42]),
    (5, 96, "open", 5, 5, [42]),
    (5, 96, "canceled", 5, 0, []),
    (5, 93, "canceled", 5, 0, []),
)


def _apply(book, step):
    if step == "reserve":
        with book.j.tx() as db:
            book.reserve(db, ORDER)
            book.step(db, CLIENT, "attempt")
    elif step == "checkpoint":
        checkpoint(book)
    else:
        assert book.ingest(step)


def _crash(path, index, after):
    journal = Journal(path, ACCOUNT, "SOL")
    book = Ledger(journal, cash=100)
    owner = Recovery(book)
    snap = dict(
        account=ACCOUNT, market="SOL", cut=1, complete=True,
        position=0, cash=100, working=[], executions=execution_summary([]),
    )
    assert book.reconcile(1, 10, snap, snap)
    Watchdog(journal).scheduled(1000, 7000, 0, True)
    owner.arm_shadow(11, 1000, 10, 1000)
    for step in STEPS[:index]:
        _apply(book, step)

    def before_commit(sql):
        if sql == "COMMIT":
            os._exit(71)

    if not after:
        journal.db.set_trace_callback(before_commit)
    _apply(book, STEPS[index])
    os._exit(72)


def _check(book, owner, committed):
    db = book.j.db
    position, cash, state, filled, leaves, keys = PREFIX[committed]
    totals = db.execute("SELECT position,cash,watermark FROM totals").fetchone()
    assert tuple(totals) == (position, cash, 1)
    orders = db.execute("SELECT client,oid,state,filled,leaves FROM orders")
    oid = 42 if committed >= 3 else None
    expected = [(CLIENT, oid, state, filled, leaves)] if state else []
    assert [tuple(row) for row in orders] == expected
    trades = db.execute("SELECT oid,tid,applied FROM trades ORDER BY tid")
    assert [tuple(row) for row in trades] == [
        (42, tid, int(committed >= 3))
        for tid, boundary in ((1, 2), (2, 5))
        if committed >= boundary
    ]
    assert [q["oid"] for q in owner.queries()] == keys
    saved = db.execute("SELECT 1 FROM events WHERE kind='checkpoint'").fetchone()
    assert bool(saved) == (committed >= 4)


@pytest.mark.parametrize(
    "index", range(len(STEPS)),
    ids=["reserve", "orphan", "bind", "checkpoint", "fill", "cancel", "funding"],
)
@pytest.mark.parametrize("after", [False, True], ids=["before_commit", "after_commit"])
def test_restart_recovers_exact_commit_prefix(tmp_path, index, after):
    path = tmp_path / "account.sqlite"
    child = multiprocessing.get_context("spawn").Process(
        target=_crash, args=(path, index, after)
    )
    child.start()
    child.join(30)
    if child.is_alive():
        child.kill()
        child.join()
    assert child.exitcode == (72 if after else 71)
    journal = Journal(path, ACCOUNT, "SOL")
    try:
        book = Ledger(journal)
        owner = Recovery(book)
        control = journal.db.execute(
            "SELECT stopped, verified_ns, heartbeat_until, cancel_at "
            "FROM control, totals, protection"
        ).fetchone()
        assert tuple(control) == (1, 0, 0, 0)
        committed = index + int(after)
        _check(book, owner, committed)
        for step in STEPS[committed:]:
            _apply(book, step)
        # A backfill overlaps both sides of the checkpoint. Neither fees
        # nor position nor funding should be counted a second time.
        for step in (FIRST, SECOND, CANCEL, FUNDING):
            _apply(book, step)
        _check(book, Recovery(book), len(STEPS))
    finally:
        journal.close()
