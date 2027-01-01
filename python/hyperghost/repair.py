"""Transactional invalidation and deterministic replay for derived JSON records."""

from __future__ import annotations

import json
import sqlite3
from dataclasses import dataclass


def _json(value):
    return json.dumps(value, sort_keys=True, allow_nan=False, separators=(",", ":"))


def _check_heights(*heights):
    if any(type(h) is not int or h < 0 for h in heights):
        raise ValueError("expected nonnegative integer block heights")


@dataclass(frozen=True)
class Derived:
    kind: str
    key: str
    first: int
    last: int
    value: object


class RepairLog:
    """One SQLite store per market. Source generations are never reused."""

    def __init__(self, path):
        self.db = sqlite3.connect(path)
        self.db.executescript("""
        CREATE TABLE IF NOT EXISTS derived(
          gen TEXT, kind TEXT, name TEXT, first INTEGER, last INTEGER, original TEXT,
          corrected TEXT, invalid INTEGER DEFAULT 0, pending INTEGER DEFAULT 0,
          PRIMARY KEY(gen,kind,name));
        CREATE INDEX IF NOT EXISTS windows ON derived(gen,last,first);
        CREATE INDEX IF NOT EXISTS view_order ON derived(gen,last,kind,name);
        CREATE TABLE IF NOT EXISTS incidents(
          gen TEXT, checkpoint INTEGER, first INTEGER, last INTEGER, detected INTEGER,
          done INTEGER DEFAULT 0, PRIMARY KEY(gen,detected));
        CREATE TABLE IF NOT EXISTS executions(id TEXT PRIMARY KEY, body TEXT);
        """)

    def close(self):
        self.db.close()

    def execution(self, key, body):
        """Immutable real ledger, outside the replay callback."""
        with self.db:
            self.db.execute(
                "INSERT OR IGNORE INTO executions VALUES (?,?)", (key, _json(body))
            )
            if self.db.execute(
                "SELECT body FROM executions WHERE id=?", (key,)
            ).fetchone()[0] != _json(body):
                raise ValueError("execution conflict")

    def append(self, gen, row: Derived):
        _check_heights(row.first, row.last)
        if (
            row.kind not in ("feature", "decision", "label", "report")
            or not row.key
            or not gen
            or row.first > row.last
        ):
            raise ValueError("invalid derived row")
        with self.db:
            self.db.execute("BEGIN IMMEDIATE")
            if self.db.execute(
                "SELECT 1 FROM incidents WHERE gen=? AND first<=? AND last>=?",
                (gen, row.last, row.first),
            ).fetchone():
                raise ValueError("retired source interval")
            self.db.execute(
                "INSERT INTO derived(gen,kind,name,first,last,original) VALUES (?,?,?,?,?,?)",
                (gen, row.kind, row.key, row.first, row.last, _json(row.value)),
            )

    def invalidate(self, gen, checkpoint, first, last, detected):
        """Commit the fence before attempting any replay. Bounds inclusive."""
        _check_heights(checkpoint, first, last, detected)
        if not checkpoint < first <= last <= detected:
            raise ValueError("invalid checkpoint span")
        with self.db:
            self.db.execute("BEGIN IMMEDIATE")
            old = self.db.execute(
                "SELECT checkpoint,first,last FROM incidents WHERE gen=? AND detected=?",
                (gen, detected),
            ).fetchone()
            if old:
                if old != (checkpoint, first, last):
                    raise ValueError("incident conflict")
                return 0
            if self.db.execute(
                "SELECT 1 FROM incidents WHERE gen=? AND detected>?",
                (gen, detected),
            ).fetchone():
                raise ValueError("newer incident")
            self.db.execute(
                "INSERT INTO incidents VALUES(?,?,?,?,?,0)",
                (gen, checkpoint, first, last, detected),
            )
            return self.db.execute(
                """UPDATE derived SET invalid=1,pending=1,corrected=NULL
                WHERE gen=? AND first<=? AND last>=?""",
                (gen, last, first),
            ).rowcount

    def replay(self, gen, detected, seed, blocks, step, derive):
        """Rebuild every pending row. Callbacks may only mutate local state.

        Open incidents are repaired together, from the earliest checkpoint among
        them, because a row can depend on more than one suspect range.
        """
        _check_heights(detected)
        with self.db:
            self.db.execute("BEGIN IMMEDIATE")
            incident = self.db.execute(
                "SELECT done FROM incidents WHERE gen=? AND detected=?",
                (gen, detected),
            ).fetchone()
            if not incident:
                raise KeyError(detected)
            if incident[0]:
                return 0
            checkpoint, detected = self.db.execute(
                "SELECT min(checkpoint),max(detected) FROM incidents WHERE gen=? AND done=0",
                (gen,),
            ).fetchone()
            rows = self.db.execute(
                "SELECT kind,name,first,last FROM derived WHERE gen=? AND pending=1 ORDER BY last,kind,name",
                (gen,),
            ).fetchall()
            # Older stores could hold fractional values in INTEGER columns.
            # No verified block would match them, stranding every later row.
            _check_heights(checkpoint, detected)
            for _, _, first, last in rows:
                _check_heights(first, last)
            stop = max(detected, rows[-1][3] if rows else detected)
            state = seed(checkpoint)
            stream = iter(blocks)
            i = 0
            for h in range(checkpoint + 1, stop + 1):
                item = next(stream, None)
                if item is None or type(item[0]) is not int or item[0] != h:
                    raise ValueError(f"need verified block {h}")
                state = step(state, h, item[1])
                while i < len(rows) and rows[i][3] == h:
                    kind, key, start, end = rows[i]
                    body = _json(derive(state, kind, key, start, end))
                    self.db.execute(
                        "UPDATE derived SET corrected=?,pending=0 WHERE gen=? AND kind=? AND name=?",
                        (body, gen, kind, key),
                    )
                    i += 1
            if i != len(rows):
                raise ValueError("pending row outside replay heights")
            self.db.execute(
                "UPDATE incidents SET done=1 WHERE gen=?",
                (gen,),
            )
            return i

    def view(self, gen):
        """Yield original evidence, invalidation, pending and publishable value.

        Membership is fixed at first iteration. Each row reflects the latest
        committed repair state at its own read, not a whole-generation snapshot.
        """
        # Derived rows are append-only except for the repair fields. An open
        # cursor across yields would block a writer or serve pre-fence values.
        limit = self.db.execute("SELECT max(rowid) FROM derived").fetchone()[0]
        after = (-1, "", "")
        while True:
            row = self.db.execute(
                """SELECT kind,name,first,last,original,corrected,invalid,pending
                FROM derived WHERE gen=? AND (last,kind,name)>(?,?,?) AND rowid<=?
                ORDER BY last,kind,name LIMIT 1""",
                (gen, *after, limit),
            ).fetchone()
            if row is None:
                return
            kind, key, start, end, original, corrected, invalid, pending = row
            after = (end, kind, key)
            source = json.loads(original)
            value = None if pending else json.loads(corrected if invalid else original)
            yield (
                Derived(kind, key, start, end, source),
                bool(invalid),
                bool(pending),
                value,
            )
