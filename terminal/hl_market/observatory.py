"""Read-only analytics over a fixed tape or a growing recorder database."""

import json
import math
import sqlite3
import time
from contextlib import closing

from . import execution, investigation, quality, scanner, store


def metadata(db, clock):
    row = db.execute("SELECT value FROM metadata WHERE key='source'").fetchone()
    source = row[0] if row else "public"
    if clock == "auto":
        clock = "exchange" if source in ("node", "node-live", "oxford") else "receipt"
    return {
        "source": source,
        "clock": clock,
    }, "exchange_ms" if clock == "exchange" else "recv"


def snapshot(db):
    return db.execute("SELECT coalesce(max(seq),0) FROM events").fetchone()[0]


def monitor(
    db,
    metric,
    *,
    coin=None,
    clock="auto",
    horizons=(100, 1000, 5000, 30000),
    tolerance_ms=500,
    fee_bps=0,
    band_bps=10,
    follow=False,
):
    if metric not in ("liquidity", "toxicity") or clock not in scanner.CLOCKS:
        raise ValueError("unknown metric or clock")
    if (
        not horizons
        or len(horizons) > 16
        or any(not 0 < h <= 3600000 for h in horizons)
        or len(set(horizons)) != len(horizons)
    ):
        raise ValueError("expected 1..16 unique horizons in 1..3600000 ms")
    if (
        not 0 <= tolerance_ms <= 60000
        or not 0 < band_bps <= 10000
        or not math.isfinite(fee_bps)
    ):
        raise ValueError("invalid tolerance, band or fee")
    info, field = metadata(db, clock)
    markets = {}
    cursor = 0
    while True:
        end = snapshot(db)
        changed = False
        while rows := store.read(db, cursor, end, coin):
            for row in rows:
                symbol = row["coin"]
                if symbol not in markets:
                    markets[symbol] = quality.Market(
                        metric, horizons, tolerance_ms, fee_bps, band_bps
                    )
                markets[symbol].step(row, field)
            cursor = rows[-1]["seq"]
            changed = True
        cursor = end
        if changed:
            results = [
                dict(**info, through_seq=end, coin=c, **r)
                for c, m in markets.items()
                for r in m.results()
            ]
            if metric == "toxicity":
                results.sort(
                    key=lambda r: (
                        r["horizon_ms"],
                        r["weighted_net_bps"] is None,
                        r["weighted_net_bps"] or 0,
                    )
                )
            yield results
        if not follow:
            if not markets:
                raise ValueError("no matching events")
            return
        time.sleep(1)


def emit(obj):
    print(json.dumps(obj, allow_nan=False), flush=True)


def run(args):
    try:
        with closing(store.open_db(args.db)) as db:
            if not math.isfinite(args.fee_bps):
                raise ValueError("invalid fee")
            if not getattr(args, "follow", False):
                db.execute("BEGIN")
            info, field = metadata(db, args.clock)
            end = snapshot(db)
            if args.command == "execute":
                result = execution.execute(
                    db,
                    args.coin,
                    field,
                    end,
                    args.side,
                    args.quantity,
                    args.fee_bps,
                    args.limit,
                    args.at_seq,
                    args.slices,
                    args.interval_ms,
                    args.tolerance_ms,
                )
                emit({**info, **result})
            elif args.command == "investigate":
                result = {
                    **info,
                    **investigation.investigate(
                        db, args.at_seq, end, args.radius, info["source"], field
                    ),
                }
                if args.html:
                    investigation.report(result, args.html)
                emit(result)
            else:
                for batch in monitor(
                    db,
                    args.command,
                    coin=args.coin,
                    clock=args.clock,
                    horizons=tuple(map(int, args.horizons.split(","))),
                    tolerance_ms=args.tolerance_ms,
                    fee_bps=args.fee_bps,
                    band_bps=args.band_bps,
                    follow=args.follow,
                ):
                    for result in batch:
                        emit(result)
    except sqlite3.Error as e:
        raise ValueError(str(e)) from e


def register(commands):
    for name, help_text in (
        ("liquidity", "visible depth concentration and same-price overlap"),
        ("toxicity", "rank maker markouts by market and horizon"),
        ("execute", "simulate an IOC sweep or scheduled slices"),
        ("investigate", "export a session-bounded event report"),
    ):
        p = commands.add_parser(name, help=help_text)
        p.set_defaults(run=run, fee_bps=0, band_bps=10)
        p.add_argument("db")
        p.add_argument("--clock", choices=scanner.CLOCKS, default="auto")
        if name != "investigate":
            p.add_argument("--coin", required=name == "execute")
            p.add_argument("--tolerance-ms", type=int, default=500)
        if name in ("execute", "toxicity"):
            p.add_argument(
                "--fee-bps", type=float, help="positive cost or negative rebate"
            )
        if name in ("toxicity", "liquidity"):
            p.add_argument("--follow", action="store_true")
            p.add_argument("--horizons", default="100,1000,5000,30000")
            if name == "liquidity":
                p.add_argument("--band-bps", type=float)
        elif name == "execute":
            p.add_argument("--side", choices=("buy", "sell"), required=True)
            p.add_argument("--quantity", type=float, required=True)
            p.add_argument("--limit", type=float)
            p.add_argument("--at-seq", type=int)
            p.add_argument("--slices", type=int, default=1)
            p.add_argument("--interval-ms", type=int, default=1000)
        else:
            p.add_argument("--at-seq", type=int, required=True)
            p.add_argument("--radius", type=int, default=25)
            p.add_argument("--html")


def panel(tape, q):
    """Trailing sample pinned to a recorded close. Respect replay bounds."""
    seq = int(q["seq"][0])
    start = getattr(tape, "start", 1)
    if not start <= seq <= getattr(tape, "end", 2**63 - 1):
        raise ValueError("outside selection")
    with closing(store.open_db(tape.path)) as db:
        db.execute("BEGIN")
        info, field = metadata(db, tape.clock)
        hit = store.read(db, seq - 1, seq)
        if not hit or hit[0]["kind"] != "book":
            raise ValueError("expected book close")
        coin = hit[0]["coin"]
        first = db.execute(
            "SELECT min(seq) FROM (SELECT seq FROM events WHERE coin=? AND seq BETWEEN ? AND ? ORDER BY seq DESC LIMIT 2000)",
            (coin, start, seq),
        ).fetchone()[0]
        rows = store.read(db, first - 1, seq, coin)
        engines = {
            name: quality.Market(name, (1000, 5000), 500, 0, 10)
            for name in ("liquidity", "toxicity")
        }
        for row in reversed(rows):
            if row["kind"] == "gap":
                first = row["seq"] + 1
                break
        for row in rows:
            if row["seq"] >= first:
                for engine in engines.values():
                    engine.step(row, field)
        result = {k: list(v.results()) for k, v in engines.items()}
        result["sweep"] = execution.execute(
            db, coin, field, seq, q["side"][0], q["quantity"][0], at_seq=seq
        )
        return {
            **info,
            **result,
            "seq": seq,
            "first": next(r["seq"] for r in rows if r["seq"] >= first),
        }
