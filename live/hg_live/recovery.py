"""Recover from a persisted projection and verify it by independently
folding a checkpoint plus its event tail. A disagreement fences the account."""

import json
import sqlite3
from hashlib import sha256
from itertools import zip_longest

from .journal import Journal, encode
from .ledger import Ledger, check_post_only
from .strategy import Intent, integer
from .watchdog import Watchdog

TABLES = {
    "orders": "client",
    "trades": "oid,tid",
    "movements": "tx",
    "funds": "time",
    "totals": "id",
}


def _matches(db, copy):
    # Compare ordered rows in lockstep. The watermark is checked separately
    # and comparison freshness is deliberately absent from recovery.
    for table, order in TABLES.items():
        cols = "id,position,cash" if table == "totals" else "*"
        sql = f"SELECT {cols} FROM {table} ORDER BY {order}"
        for actual, expected in zip_longest(db.execute(sql), copy.execute(sql)):
            if actual != expected:
                return False
    return True


def state(db):
    values = {
        k: [list(r) for r in db.execute(f"SELECT * FROM {k} ORDER BY {sort}")]
        for k, sort in TABLES.items()
    }
    values["totals"][0] = values["totals"][0][:3] + [-1, 0]
    return values


def checkpoint(book):
    with book.j.tx() as db:
        try:
            raw = encode(state(db))
            replay(book, db)
        except Exception as exc:
            # Revoke clearance under the same writer lock, then propagate
            # the verification error only once the stop has committed.
            book.j.fence(db, "checkpoint verification failed")
            failure = exc
        else:
            db.execute("""CREATE TABLE IF NOT EXISTS checkpoint(
                id INTEGER PRIMARY KEY CHECK(id=1), seq INTEGER, hash TEXT, payload TEXT)""")
            seq = book.j.write(db, "checkpoint", dict(sha=sha256(raw.encode()).hexdigest()))
            digest = db.execute("SELECT hash FROM events WHERE seq=?", (seq,)).fetchone()[0]
            db.execute(
                "INSERT OR REPLACE INTO checkpoint VALUES(1,?,?,?)", (seq, digest, raw)
            )
            return seq
    raise failure


def replay(book, db):
    replay_account(book.j.account, db)


class _ProjectionJournal(Journal):
    @staticmethod
    def write(db, kind, event):
        # The source journal was verified before replay. Its projection
        # needs ledger mutations but no second, discarded event history.
        pass


def replay_account(account, db):
    Journal.verify(db)
    # Checkpoints omit comparison metadata. Freshness expires on restart,
    # but the highest cut (including failed comparisons) must survive it.
    openings, watermark = 0, -1
    for kind, body in db.execute(
        "SELECT kind,body FROM events WHERE kind IN ('opening','comparison')"
    ):
        if kind == "opening":
            openings += 1
        else:
            watermark = max(watermark, integer(json.loads(body)["cut"]))
    # Reopening a database missing its totals row initializes it again.
    # That second baseline cannot erase the balance before the checkpoint.
    if openings != 1:
        raise ValueError("expected one ledger opening")
    if db.execute("SELECT watermark FROM totals").fetchone()[0] != watermark:
        raise ValueError("comparison watermark differs from journal")
    copy = sqlite3.connect(":memory:", isolation_level=None)
    copy.row_factory = sqlite3.Row
    scratch = object.__new__(_ProjectionJournal)
    from threading import RLock

    scratch.db, scratch.lock, scratch.account = copy, RLock(), account
    copy.executescript("""CREATE TABLE control(version,stopped,reason,epoch);
        INSERT INTO control VALUES(0,1,'scratch',0);""")
    shadow = Ledger(scratch)
    start = 0
    try:
        if db.execute("SELECT 1 FROM sqlite_master WHERE name='checkpoint'").fetchone():
            cp = db.execute("SELECT * FROM checkpoint").fetchone()
            start = cp["seq"] if cp else 0
            if not cp:
                raise ValueError("missing checkpoint")
            e = db.execute("SELECT * FROM events WHERE seq=?", (start,)).fetchone()
            if (
                not e
                or e["kind"] != "checkpoint"
                or cp["hash"] != e["hash"]
                or sha256(cp["payload"].encode()).hexdigest()
                != json.loads(e["body"])["sha"]
            ):
                raise ValueError("checkpoint integrity")
            for table, rows in json.loads(cp["payload"]).items():
                if table not in TABLES:
                    raise ValueError("checkpoint schema")
                copy.execute(f"DELETE FROM {table}")
                if table == "trades":
                    # Legacy checkpoints can contain fills applied before
                    # the post-only check. Orphans still await binding.
                    for _, _, body, applied in rows:
                        if applied:
                            check_post_only(json.loads(body))
                if rows:
                    markers = ",".join("?" for _ in rows[0])
                    copy.executemany(f"INSERT INTO {table} VALUES({markers})", rows)
        # Journal.verify covers every event, including raw wire messages.
        # Only the following rows are inputs to the ledger projection.
        for event in db.execute(
            """SELECT kind,body FROM events WHERE seq>?
               AND kind IN ('opening','reserved','evidence','transition')
               ORDER BY seq""",
            (start,),
        ):
            kind, p = event[0], json.loads(event[1])
            if kind == "opening":
                copy.execute(
                    "UPDATE totals SET position=?,cash=?", (p["position"], p["cash"])
                )
            elif kind == "reserved":
                with scratch.tx() as work:
                    shadow.reserve(
                        work,
                        Intent(
                            p["client"],
                            p["qty"],
                            p["price"],
                            p["deadline"],
                            p["strategy"],
                        ),
                    )
            elif kind == "evidence":
                if not shadow.ingest(p):
                    raise ValueError("disputed history")
            elif kind == "transition" and p["kind"] in (
                "attempt",
                "cancel",
                "cancel_ack",
                "cancel_failed",
            ):
                with scratch.tx() as work:
                    shadow.step(work, p["client"], p["kind"], p["value"])
        if not _matches(db, copy):
            raise ValueError("projection differs from journal")
    finally:
        copy.close()


class Recovery:
    def __init__(self, book):
        self.book = book
        self.j = book.j
        # The stop must commit even if replay fails. Capture its epoch in
        # that same transaction, before another owner can start recovery.
        with self.j.tx() as db:
            self.j.fence(db, "restart")
            epoch = db.execute("SELECT epoch FROM control").fetchone()[0]
        Watchdog(self.j)
        with self.j.tx() as db:
            if not db.execute(
                "SELECT 1 FROM control WHERE epoch=? AND stopped=1", (epoch,)
            ).fetchone():
                raise PermissionError("restart superseded")
            db.execute("UPDATE totals SET verified_ns=0")
            db.execute("UPDATE protection SET heartbeat_until=0,cancel_at=0")
            replay(book, db)
            self.epoch = epoch

    def queries(self):
        # A single SELECT sees a consistent snapshot without a writer lock.
        with self.j.lock:
            db = self.j.db
            if db.in_transaction:
                raise RuntimeError("cannot query inside a transaction")
            return [
                dict(type="orderStatus", user=self.j.account, oid=key)
                # A fill can be durable before any status binds its venue
                # ID. Several such trades need just one lookup per order.
                for (key,) in db.execute(
                    """SELECT coalesce(oid, client) FROM orders WHERE leaves!=0
                    UNION SELECT oid FROM trades WHERE applied=0
                    ORDER BY 1"""
                )
            ]

    def arm_shadow(self, now, wall_ms, max_age, ttl):
        """Caller must reauthorize a fresh, quiescent account after a full cut."""
        for x in (now, wall_ms, max_age, ttl):
            integer(x, 1)
        with self.j.tx() as db:
            c = db.execute("SELECT * FROM control").fetchone()
            t = db.execute("SELECT * FROM totals").fetchone()
            p = db.execute("SELECT * FROM protection").fetchone()
            if (
                c["epoch"] != self.epoch
                or not c["stopped"]
                or not t["verified_ns"]
                or not 0 <= now - t["verified_ns"] < max_age
                or db.execute("SELECT 1 FROM orders WHERE leaves!=0 LIMIT 1").fetchone()
                or db.execute(
                    "SELECT 1 FROM events WHERE kind='dispute' LIMIT 1"
                ).fetchone()
                or p["cancel_at"] <= wall_ms + 1000
            ):
                raise PermissionError("recovery incomplete")
            db.execute("UPDATE control SET stopped=0,reason='shadow'")
            db.execute("UPDATE protection SET heartbeat_until=?", (integer(now + ttl),))
            self.j.write(db, "shadow_authorized", dict(epoch=self.epoch))
            return self.epoch
