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
    mark_policy="asof",
    max_quote_age_ms=None,
    min_count_coverage=0.8,
    min_notional_coverage=0.8,
    min_matured=500,
    block_ms=60000,
    bootstrap_reps=400,
):
    if metric not in ("liquidity", "toxicity") or clock not in scanner.CLOCKS:
        raise ValueError("unknown metric or clock")
    if (
        not horizons
        or len(horizons) > 16
        or any(type(h) is not int or not 0 < h <= 3600000 for h in horizons)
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
    if mark_policy not in ("asof", "next", "block") or (
        mark_policy == "block" and info["source"] == "public"
    ):
        raise ValueError("block marks require a native tape and a valid policy")
    if (
        any(type(x) is not int for x in (min_matured, block_ms, bootstrap_reps))
        or not 0 <= min_count_coverage <= 1
        or not 0 <= min_notional_coverage <= 1
        or min_matured < 1
        or block_ms < 1
        or not 0 <= bootstrap_reps <= 2000
        or (max_quote_age_ms is not None and not 0 <= max_quote_age_ms <= 60000)
    ):
        raise ValueError("invalid coverage, quote age or bootstrap options")
    markets = {}
    cursor = 0
    while True:
        # Pin all pages of one batch across concurrent retention. Leave
        # caller transactions alone and release our snapshot before yielding.
        own_snapshot = not db.in_transaction
        if own_snapshot:
            db.execute("BEGIN")
        try:
            end = snapshot(db)
            changed = False
            while rows := store.read(db, cursor, end, coin):
                for row in rows:
                    symbol = row["coin"]
                    if symbol not in markets:
                        markets[symbol] = quality.Market(
                            metric,
                            horizons,
                            tolerance_ms,
                            fee_bps,
                            band_bps,
                            mark_policy=mark_policy,
                            max_quote_age_ms=max_quote_age_ms,
                            block_ms=block_ms,
                            bootstrap_reps=bootstrap_reps,
                        )
                    markets[symbol].step(row, field)
                cursor = rows[-1]["seq"]
                changed = True
            cursor = end
        finally:
            if own_snapshot:
                db.rollback()
        if changed:
            results = [
                dict(**info, through_seq=end, coin=c, **r)
                for c, m in markets.items()
                for r in m.results()
            ]
            if metric == "toxicity":
                rank_results(
                    results, min_matured, min_count_coverage, min_notional_coverage
                )
            yield results
        if not follow:
            if not markets:
                raise ValueError("no matching events")
            return
        time.sleep(1)


def rank_results(results, min_matured=500, min_count=0.8, min_usd=0.8):
    for row in results:
        row["ranking_thresholds"] = {
            "min_matured": min_matured,
            "min_count_coverage": min_count,
            "min_notional_coverage": min_usd,
        }
        row["eligible"] = (
            row["matured"] >= min_matured
            and (row["count_coverage"] or 0) >= min_count
            and (row["notional_coverage"] or 0) >= min_usd
        )
        row["pre_mid_source"] = (
            "previous_block_close"
            if row.get("source") in ("node", "node-live", "oxford")
            else "prior_quote"
        )
        row["rank"] = None

    def horizon(r):
        return r["horizon_ms"] or r["horizon_blocks"]

    results.sort(
        key=lambda r: (
            horizon(r),
            not r["eligible"],
            r["weighted_net_bps"] if r["eligible"] else 0,
            r["coin"],
        )
    )
    ranks = {}
    for row in results:
        if row["eligible"]:
            h = horizon(row)
            ranks[h] = ranks.get(h, 0) + 1
            row["rank"] = ranks[h]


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
                    execution_policy=args.execution_policy,
                    latency_ms=args.latency_ms,
                    depletion=args.depletion,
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
                    mark_policy=args.mark_policy,
                    max_quote_age_ms=args.max_quote_age_ms,
                    min_count_coverage=args.min_count_coverage,
                    min_notional_coverage=args.min_notional_coverage,
                    min_matured=args.min_matured,
                    block_ms=args.block_ms,
                    bootstrap_reps=args.bootstrap_reps,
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
            p.add_argument(
                "--mark-policy", choices=("asof", "next", "block"), default="asof"
            )
            p.add_argument("--max-quote-age-ms", type=int)
            p.set_defaults(
                min_count_coverage=0.8,
                min_notional_coverage=0.8,
                min_matured=500,
                block_ms=60000,
                bootstrap_reps=400,
            )
            if name == "toxicity":
                p.add_argument("--min-count-coverage", type=float)
                p.add_argument("--min-notional-coverage", type=float)
                p.add_argument("--min-matured", type=int)
                p.add_argument("--block-ms", type=int)
                p.add_argument("--bootstrap-reps", type=int)
            if name == "liquidity":
                p.add_argument("--band-bps", type=float)
        elif name == "execute":
            p.add_argument("--side", choices=("buy", "sell"), required=True)
            p.add_argument(
                "--execution-policy", choices=("asof", "next"), default="asof"
            )
            p.add_argument("--latency-ms", type=int, default=0)
            p.add_argument(
                "--depletion", choices=execution.MODELS, default="conservative"
            )
            p.add_argument("--quantity", required=True)
            p.add_argument("--limit")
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
        for r in result["toxicity"]:
            r.update(info, coin=coin)
        rank_results(result["toxicity"])
        result["sweep"] = execution.execute(
            db, coin, field, seq, q["side"][0], q["quantity"][0], at_seq=seq
        )
        return {
            **info,
            **result,
            "seq": seq,
            "first": next(r["seq"] for r in rows if r["seq"] >= first),
        }
