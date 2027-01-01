"""One persistent budget database per egress IP, shared by all accounts."""

import os
import sqlite3
from contextlib import contextmanager
from threading import Lock

from .feed import address
from .strategy import integer


def _check_key(key):
    # SQLite TEXT affinity would otherwise let True or 1 complete "1".
    if type(key) is not str or not key:
        raise ValueError("request id must be a nonempty string")


class Throttle:
    """Request IDs are nonempty strings, unique for the life of the database."""

    def __init__(self, path, weight=1200, reserve=50, slots=100, cancel_slots=5):
        self.lock = Lock()
        self.weight = integer(weight, 1)
        self.reserve = integer(reserve, 1)
        self.slots = integer(slots, 1)
        self.cancel_slots = integer(cancel_slots, 1)
        if not self.reserve < weight <= 1200 or not self.cancel_slots < slots <= 100:
            raise ValueError("invalid budgets")
        path = os.fspath(path)
        if os.fsdecode(path) in ("", ":memory:"):
            raise ValueError("a throttle requires a persistent file")
        db = self.db = sqlite3.connect(
            path, isolation_level=None, check_same_thread=False
        )
        db.executescript("""
        PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS quota(account TEXT PRIMARY KEY,cap INTEGER,used INTEGER);
        CREATE TABLE IF NOT EXISTS requests(id TEXT PRIMARY KEY, stamp INTEGER,
         weight INTEGER, pending INTEGER, account TEXT);
        CREATE INDEX IF NOT EXISTS rolling ON requests(stamp);
        CREATE INDEX IF NOT EXISTS pending ON requests(pending) WHERE pending=1;
        """)

    def sync(self, account, limit, used):
        with self.lock:
            self.db.execute(
                """INSERT INTO quota VALUES(?,?,?) ON CONFLICT(account)
                DO UPDATE SET cap=excluded.cap,used=max(used,excluded.used)""",
                (address(account), integer(limit, 1), integer(used)),
            )

    def charge(self, account, key, now_ms, kind, n):
        if kind not in (
            "order",
            "batchModify",
            "cancel",
            "cancelByCloid",
            "scheduleCancel",
        ):
            raise ValueError("unsupported action")
        account = address(account)
        n = integer(n, 1)
        integer(now_ms, 1)
        _check_key(key)
        emergency = kind in ("cancel", "cancelByCloid", "scheduleCancel")
        db = self.db
        with self.lock:
            db.execute("BEGIN IMMEDIATE")
            try:
                row = db.execute(
                    "SELECT cap,used FROM quota WHERE account=?", (account,)
                ).fetchone()
                if not row:
                    raise PermissionError("unknown address allowance")
                limit, used = row
                if emergency:
                    # SQLite promotes overflowing integer sums to REAL.
                    # Keep the durable count exact after a cancellation.
                    limit = min(limit + 100000, limit * 2, 2**63 - 1)
                if used + n > limit:
                    raise PermissionError("address budget")
                stamp = db.execute("SELECT max(stamp) FROM requests").fetchone()[0]
                if stamp and now_ms < stamp:
                    raise PermissionError("clock reversal")
                pending = db.execute(
                    "SELECT count(*) FROM requests WHERE pending=1"
                ).fetchone()[0]
                weight = db.execute(
                    "SELECT coalesce(sum(weight),0) FROM requests WHERE stamp>?",
                    (now_ms - 60000,),
                ).fetchone()[0]
                cost = 1 + n // 40
                if pending >= self.slots - (
                    0 if emergency else self.cancel_slots
                ) or weight + cost > self.weight - (0 if emergency else self.reserve):
                    raise PermissionError("reserved capacity")
                if not db.execute(
                    """INSERT INTO requests VALUES(?,?,?,1,?)
                    ON CONFLICT(id) DO NOTHING""",
                    (key, now_ms, cost, account),
                ).rowcount:
                    raise ValueError("duplicate request id")
                db.execute("UPDATE quota SET used=used+? WHERE account=?", (n, account))
                db.execute("COMMIT")
            except BaseException:
                db.execute("ROLLBACK")
                raise
        return cost

    @contextmanager
    def rehearsal(self, account, key, now_ms, kind, n):
        """Offline only. Release the local slot, retaining every quota charge.
        An uncertain external request must instead use charge and completed.
        """
        cost = self.charge(account, key, now_ms, kind, n)
        try:
            yield cost
        finally:
            self.completed(account, key)

    def completed(self, account, key):
        _check_key(key)
        with self.lock:
            if not self.db.execute(
                """UPDATE requests SET pending=0
                    WHERE id=? AND account=? AND pending=1""",
                (key, address(account)),
            ).rowcount:
                raise ValueError("unknown completion")

    def close(self):
        self.db.close()
