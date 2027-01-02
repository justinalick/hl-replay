"""Single-account event store. Never put raw private journals in a checkout."""

import json
import os
import sqlite3
from contextlib import contextmanager
from hashlib import sha256
from threading import RLock

from .feed import address


def encode(obj):
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), allow_nan=False)


def digest(prev, seq, kind, body):
    return sha256(encode([prev, seq, kind, body]).encode()).hexdigest()


def require_transaction(db):
    if not db.in_transaction:
        raise RuntimeError("write outside transaction")


class Journal:
    def __init__(self, path, account, market):
        self.lock = RLock()
        self.account, self.market = address(account), market
        path = os.fspath(path)
        if os.fsdecode(path) == ":memory:":
            raise ValueError("a journal requires a persistent file")
        fd = os.open(path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
        try:
            if os.fstat(fd).st_mode & 0o077:
                raise PermissionError("journal must be owner-only")
        finally:
            os.close(fd)
        db = self.db = sqlite3.connect(
            path, isolation_level=None, check_same_thread=False, timeout=3
        )
        db.row_factory = sqlite3.Row
        self.database = db.execute("PRAGMA database_list").fetchone()[2]
        try:
            # Public tapes also have an events table. Do not switch an
            # unrelated file to WAL or replace a lost journal table.
            tables = {
                row[0] for row in db.execute(
                    "SELECT name FROM sqlite_master "
                    "WHERE type='table' AND name NOT GLOB 'sqlite_*'"
                )
            }
            if tables and not {"binding", "events", "control"} <= tables:
                raise ValueError("incomplete or incompatible journal schema")
            db.execute("PRAGMA journal_mode=WAL")
            db.execute("PRAGMA synchronous=FULL")
            # Publish the three tables and their ownership atomically.
            with self.tx():
                db.execute("""
                CREATE TABLE IF NOT EXISTS binding(id INTEGER PRIMARY KEY CHECK(id=1),
                  account TEXT, market TEXT, schema_version INTEGER);
                """)
                db.execute("""
                CREATE TABLE IF NOT EXISTS events(seq INTEGER PRIMARY KEY,
                  kind TEXT NOT NULL, body TEXT NOT NULL, hash TEXT NOT NULL);
                """)
                db.execute("""
                CREATE INDEX IF NOT EXISTS disputes ON events(kind) WHERE kind='dispute';
                """)
                db.execute("""
                CREATE INDEX IF NOT EXISTS unprojected ON events(kind) WHERE kind='private';
                """)
                db.execute("""
                CREATE INDEX IF NOT EXISTS comparison_events ON events(seq) WHERE kind='comparison';
                """)
                db.execute("""
                CREATE TABLE IF NOT EXISTS control(id INTEGER PRIMARY KEY CHECK(id=1),
                  epoch INTEGER, stopped INTEGER, reason TEXT, version INTEGER);
                """)
                # Only an empty store can acquire an owner. Reconstructing a
                # missing control row could give an old writer its epoch back.
                binding = db.execute("SELECT * FROM binding").fetchone()
                control = db.execute("SELECT * FROM control").fetchone()
                if binding is None and not db.execute("SELECT 1 FROM events LIMIT 1").fetchone():
                    if control is None:
                        db.execute("INSERT INTO control VALUES(1,0,1,'boot',0)")
                    elif tuple(control) != (1, 0, 1, "boot", 0):
                        raise ValueError("journal missing binding")
                    db.execute("INSERT INTO binding VALUES(1,?,?,1)", (self.account, market))
                elif not binding or not control or tuple(binding) != (1, self.account, market, 1):
                    raise ValueError("journal scope or schema")
        except BaseException:
            db.close()
            raise

    def initialize(self, schema):
        # sqlite3.executescript implicitly commits a pending transaction.
        # Serialize with other writers and refuse same-thread reentry.
        with self.lock:
            if self.db.in_transaction:
                raise RuntimeError("service initialization inside journal transaction")
            self.db.executescript(schema)

    @contextmanager
    def tx(self):
        with self.lock:
            self.db.execute("BEGIN IMMEDIATE")
            try:
                yield self.db
                self.db.execute("COMMIT")
            except BaseException:
                if self.db.in_transaction:
                    self.db.execute("ROLLBACK")
                raise

    @staticmethod
    def write(db, kind, event):
        require_transaction(db)
        last = db.execute(
            "SELECT seq,hash FROM events ORDER BY seq DESC LIMIT 1"
        ).fetchone()
        seq, prev = (last[0] + 1, last[1]) if last else (1, "")
        # The events column has TEXT affinity. Hash the same type we read.
        if not isinstance(kind, str):
            raise ValueError("event kind must be text")
        body = encode(event)
        db.execute(
            "INSERT INTO events VALUES(?,?,?,?)",
            (seq, kind, body, digest(prev, seq, kind, body)),
        )
        # The standalone recorder stores these observations without
        # projecting them. Revoke an existing clearance in the same commit.
        if kind == "private" and (
            db.execute("SELECT 1 FROM control WHERE stopped=0").fetchone()
            or (
                db.execute(
                    "SELECT 1 FROM sqlite_master WHERE type='table' AND name='totals'"
                ).fetchone()
                and db.execute("SELECT 1 FROM totals WHERE verified_ns!=0").fetchone()
            )
        ):
            Journal.fence(db, "unprojected private evidence")
        return seq

    def append(self, kind, event):
        with self.tx() as db:
            return self.write(db, kind, event)

    @classmethod
    def fence(cls, db, reason, **detail):
        require_transaction(db)
        db.execute("UPDATE control SET stopped=1,reason=?,epoch=epoch+1", (reason,))
        # A standalone recorder may not have initialized the ledger yet.
        if db.execute(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='totals'"
        ).fetchone():
            db.execute("UPDATE totals SET verified_ns=0")
        cls.write(db, "stop", dict(reason=reason, **detail))

    def stop(self, reason):
        with self.tx() as db:
            self.fence(db, reason)

    @staticmethod
    def verify(db, seq=0, prev=""):
        rows = (
            db.execute("SELECT * FROM events ORDER BY seq")
            if seq == 0
            else db.execute("SELECT * FROM events WHERE seq>? ORDER BY seq", (seq,))
        )
        for row in rows:
            seq += 1
            prev = digest(prev, seq, row["kind"], row["body"])
            if row["seq"] != seq or prev != row["hash"]:
                raise ValueError("damaged event chain")
        return seq, prev

    def close(self):
        self.db.close()
