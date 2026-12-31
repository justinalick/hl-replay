"""Offline inspection of a single committed snapshot. Never opens a writer."""

import sqlite3
import stat
from collections import Counter
from contextlib import closing, contextmanager
from pathlib import Path

from .feed import address
from .journal import Journal
from .recovery import replay_account


@contextmanager
def reader(path, account, market):
    path = Path(path)
    mode = path.lstat().st_mode
    if not stat.S_ISREG(mode) or mode & 0o077:
        raise PermissionError("expected an owner-only regular journal")
    uri = path.resolve(strict=True).as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True, isolation_level=None)) as db:
        db.row_factory = sqlite3.Row
        db.execute("PRAGMA query_only=ON")
        db.execute("PRAGMA trusted_schema=OFF")
        db.execute("BEGIN")
        row = db.execute("SELECT * FROM binding WHERE id=1").fetchone()
        if not row or tuple(row) != (1, address(account), market, 1):
            raise ValueError("journal scope or schema")
        yield db


def status(db):
    """Summarize recorded state only. No raw evidence or free-form stop text."""
    control = db.execute("SELECT * FROM control").fetchone()
    totals = db.execute("SELECT * FROM totals").fetchone()
    disputes = db.execute(
        "SELECT count(*) FROM events WHERE kind='dispute'"
    ).fetchone()[0]
    raw_only = db.execute(
        "SELECT count(*) FROM events WHERE kind='private'"
    ).fetchone()[0]
    orphans = db.execute("SELECT count(*) FROM trades WHERE applied=0").fetchone()[0]
    if disputes:
        # Disputed evidence is intentionally not applied. Do not project
        # through it or give a false range from the remaining rows.
        Journal.verify(db)
    else:
        account = db.execute("SELECT account FROM binding").fetchone()[0]
        replay_account(account, db)
    counts = Counter()
    low = high = totals["position"]
    for stage, leaves in db.execute("SELECT state,leaves FROM orders WHERE leaves!=0"):
        if stage not in ("reserved", "unknown", "open", "cancel_pending"):
            raise ValueError("unexpected working state")
        counts[stage] += 1
        low += min(0, leaves)
        high += max(0, leaves)
    incomplete = disputes or raw_only or orphans
    return dict(
        exchange_writes=False,
        epoch=control["epoch"],
        stopped=bool(control["stopped"]),
        last_cut=totals["watermark"] if totals["watermark"] >= 0 else None,
        disputes=disputes,
        unbound_fills=orphans,
        unprojected_events=raw_only,
        working_by_state=dict(counts),
        local_position_lots=None if incomplete else totals["position"],
        local_range_lots=None if incomplete else [low, high],
    )
