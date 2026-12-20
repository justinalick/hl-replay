"""Single writer, concurrent read-only consumers. Arrival sequence is authoritative."""

import json
import sqlite3
import time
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
    if write:
        db.execute("PRAGMA journal_mode=WAL")
        db.executescript(SCHEMA)
        with db:
            db.execute("INSERT OR IGNORE INTO metadata VALUES('schema','1')")
    if db.execute("SELECT value FROM metadata WHERE key='schema'").fetchone() != ("1",):
        db.close()
        raise ValueError("unsupported tape")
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
    if coin:
        where += " AND coin=?"
        args.append(coin)
    rows = db.execute(
        f"SELECT {FIELDS} FROM events WHERE {where} ORDER BY seq LIMIT ?",
        [*args, limit],
    ).fetchall()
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


def prune(db, cutoff):
    with db:
        db.execute("DELETE FROM events WHERE recv<?", (cutoff,))


def export(db, out):
    import polars as pl

    root = Path(out)
    root.mkdir(parents=True, exist_ok=False)
    cur = db.execute(f"SELECT {FIELDS} FROM events ORDER BY seq")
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
            folder = root / coin.encode().hex() / str(day)
            folder.mkdir(parents=True, exist_ok=True)
            chunk.write_parquet(
                folder / f"{chunk['seq'][0]}.parquet", compression="zstd"
            )
        count += len(rows)
    (root / "manifest.json").write_text(
        json.dumps(
            {"schema": 1, "rows": count, "time_unit": "ms", "coin_path": "UTF-8 hex"}
        )
    )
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
