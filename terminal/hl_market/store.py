"""Single writer, concurrent read-only consumers. Arrival sequence is authoritative."""

import glob
import json
import os
import secrets
import shutil
import sqlite3
import stat
import time
from contextlib import contextmanager
from pathlib import Path

SCHEMA = """
CREATE TABLE IF NOT EXISTS events(
 seq INTEGER PRIMARY KEY AUTOINCREMENT, coin TEXT NOT NULL, kind TEXT NOT NULL,
 recv INTEGER NOT NULL, exchange_ms INTEGER, payload TEXT NOT NULL, trade_key TEXT,
 UNIQUE(coin,exchange_ms,trade_key));
CREATE INDEX IF NOT EXISTS clock ON events(recv);
CREATE INDEX IF NOT EXISTS tape ON events(coin,seq);
CREATE TABLE IF NOT EXISTS metadata(key TEXT PRIMARY KEY,value TEXT);
"""
FIELDS = "seq,coin,kind,recv,exchange_ms,payload"


def open_db(path, write=False):
    uri = Path(path).resolve().as_uri()
    db = sqlite3.connect(
        uri + ("?mode=rwc" if write else "?mode=ro"), uri=True, timeout=10
    )
    try:
        if write:
            # Check ownership before journal_mode or DDL can change an
            # unrelated database or a tape from a different schema version.
            names = {
                row[0] for row in db.execute(
                    "SELECT name FROM sqlite_master WHERE name NOT GLOB 'sqlite_*'"
                )
            }
            if names and (
                not {"events", "metadata"} <= names
                or db.execute("SELECT value FROM metadata WHERE key='schema'").fetchone()
                != ("1",)
            ):
                raise ValueError("unsupported tape")
            db.execute("PRAGMA journal_mode=WAL")
            with db:
                db.executescript("BEGIN IMMEDIATE;\n" + SCHEMA)
                db.execute("INSERT OR IGNORE INTO metadata VALUES('schema','1')")
        elif db.execute("SELECT value FROM metadata WHERE key='schema'").fetchone() != ("1",):
            raise ValueError("unsupported tape")
    except BaseException:
        db.close()
        raise
    return db


def append(db, events):
    with db:
        db.executemany(
            "INSERT INTO events(coin,kind,recv,exchange_ms,payload,trade_key) VALUES(?,?,?,?,?,?) ON CONFLICT(coin,exchange_ms,trade_key) DO NOTHING",
            [
                (
                    coin,
                    kind,
                    recv,
                    ts,
                    json.dumps(data, allow_nan=False, separators=(",", ":")),
                    str(data["tid"]) if kind == "trade" else None,
                )
                for coin, kind, recv, ts, data in events
            ],
        )


def read(db, after=0, until=None, coin=None, limit=4096):
    args = [after, until if until is not None else 2**63 - 1]
    where = "seq>? AND seq<=?"
    if coin is not None:
        where += " AND coin=?"
        args.append(coin)
    rows = db.execute(
        f"SELECT {FIELDS} FROM events WHERE {where} ORDER BY seq LIMIT ?",
        [*args, limit],
    )
    try:
        return [
            {
                "seq": i,
                "coin": c,
                "kind": k,
                "recv": r,
                "exchange_ms": t,
                "data": json.loads(p),
            }
            for i, c, k, r, t, p in rows
        ]
    finally:
        rows.close()


def prune(db, cutoff):
    with db:
        db.execute("DELETE FROM events WHERE recv<?", (cutoff,))


@contextmanager
def _export_lock(root):
    """Exclude other exporters from cleanup through publication, even across tapes."""
    path = root.with_name(f".{root.name}.hyperghost-export.lock")
    busy = FileExistsError(f"export already in progress: {root}")
    if os.name == "nt":
        # Delete on last close, including process termination.
        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_TEMPORARY
        try:
            fd = os.open(path, flags)
        except (FileExistsError, PermissionError):
            if path.exists():
                raise busy from None
            raise
        try:
            yield
        finally:
            os.close(fd)
        return

    import fcntl

    flags = os.O_RDWR | os.O_NOFOLLOW | os.O_NONBLOCK
    signature = b"hyperghost parquet export lock v1\n"
    try:
        fd = os.open(path, flags | os.O_CREAT | os.O_EXCL, 0o600)
        created = True
    except FileExistsError:
        try:
            fd = os.open(path, flags)
        except FileNotFoundError:
            raise busy from None
        created = False
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            entry = path.lstat()
        except (BlockingIOError, FileNotFoundError):
            raise busy from None
        # A previous owner may have unlinked this inode after our open.
        if not os.path.samestat(entry, os.fstat(fd)):
            raise busy
        if not stat.S_ISREG(entry.st_mode):
            raise busy
        if created:
            os.write(fd, signature)
        elif entry.st_size and os.read(fd, len(signature) + 1) != signature:
            raise busy
        # An empty file could predate this export or be left by a crash
        # before the signature write. Lock it without changing or removing it.
        try:
            yield
        finally:
            if created or entry.st_size:
                path.unlink(missing_ok=True)
    finally:
        os.close(fd)


def export(db, out):
    """Write the tape as Parquet. ``out`` appears only once the export is complete.

    Files are staged in a unique sibling directory, ``manifest.json`` is written
    last inside it, and the directory is renamed into place. A failure removes the
    staging directory, so a retry to the same path works. A retry also removes
    staging directories that a killed export to the same name left behind.
    A concurrent export to the same destination raises FileExistsError.
    """
    root = Path(out)
    if root.exists():
        raise FileExistsError(f"export destination exists: {root}")
    root.parent.mkdir(parents=True, exist_ok=True)
    with _export_lock(root):
        if root.exists():
            raise FileExistsError(f"export destination exists: {root}")
        return _export_locked(db, root)


def _export_locked(db, root):
    import polars as pl

    # Audit R5e: polars globs such as parent/**/*.parquet also match hidden
    # directories. Only clean up staging areas created by this exporter.
    # A matching name alone may be another complete export or user data.
    marker = ".hyperghost-export-stage"
    pattern = glob.escape(f".{root.name}.partial-") + "[0-9a-f]" * 16
    for stale in root.parent.glob(pattern):
        if (stale / marker).is_file() and not (stale / "manifest.json").exists():
            shutil.rmtree(stale, ignore_errors=True)
    # Audit R5d: mkdir applies the umask, which mkdtemp's 0700 would not.
    work = root.parent / f".{root.name}.partial-{secrets.token_hex(8)}"
    work.mkdir()
    try:
        # Publish only the inner directory. The ownership marker stays
        # with the staging area even if killed just before the rename.
        (work / marker).touch()
        stage = work / "data"
        stage.mkdir()
        cur = db.execute(f"SELECT {FIELDS} FROM events ORDER BY seq")
        try:
            count = 0
            while rows := cur.fetchmany(10000):
                frame = pl.DataFrame(
                    rows,
                    schema={
                        "seq": pl.Int64,
                        "coin": pl.String,
                        "kind": pl.String,
                        "recv": pl.Int64,
                        "exchange_ms": pl.Int64,
                        "payload": pl.String,
                    },
                    orient="row",
                )
                frame = frame.with_columns(
                    pl.from_epoch("recv", time_unit="ms").dt.date().alias("utc")
                )
                for (coin, day), chunk in frame.partition_by(
                    ["coin", "utc"], as_dict=True
                ).items():
                    folder = stage / coin.encode().hex() / str(day)
                    folder.mkdir(parents=True, exist_ok=True)
                    chunk.write_parquet(
                        folder / f"{chunk['seq'][0]}.parquet", compression="zstd"
                    )
                count += len(rows)
        finally:
            # A retained export exception can keep the cursor and its
            # WAL snapshot alive long after the staging area is removed.
            cur.close()
        (stage / "manifest.json").write_text(
            json.dumps(
                {"schema": 1, "rows": count, "time_unit": "ms", "coin_path": "UTF-8 hex"}
            )
        )
        if root.exists():
            raise FileExistsError(f"export destination exists: {root}")
        os.rename(stage, root)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    return count


def status(db):
    return [
        {
            "coin": c,
            "kind": k,
            "count": n,
            "last_recv_ms": r,
            "age_ms": int(time.time() * 1000) - r,
        }
        for c, k, n, r in db.execute(
            "SELECT coin,kind,count(*),max(recv) FROM events GROUP BY coin,kind"
        )
    ]
