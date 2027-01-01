"""Causal taker sweeps. No order submission or amendments to the tape."""

from decimal import getcontext, localcontext
from functools import wraps
from math import isfinite

from .depletion import MODELS, Inventory, Scenario, dec
from .quality import book, positive
from .store import read
from .timing import MS, stamp


def _working_precision(func):
    @wraps(func)
    def run(*args, **kwargs):
        if getcontext().prec >= 28:
            return func(*args, **kwargs)
        # A caller may use a narrow display precision. Preserve its traps
        # but keep enough working digits for slice quantities and cash.
        with localcontext() as ctx:
            ctx.prec = 28
            return func(*args, **kwargs)

    return run


@_working_precision
def walk(data, side, quantity, limit=None):
    """Single snapshot walk retained for callers of the original Python API."""
    if side not in ("buy", "sell"):
        raise ValueError("invalid side")
    positive(quantity)
    if limit is not None:
        positive(limit)
    inv = Inventory(None, side, None)
    inv.observe({"data": data})
    return list(
        inv.sweep(
            dec(quantity), None if limit is None else dec(limit), "optimistic", {}
        )
    )


def arrival(db, coin, clock, end, at_seq, tolerance):
    if at_seq is not None and (type(at_seq) is not int or not 1 <= at_seq <= end):
        raise ValueError("unknown sequence for this market")
    at = end if at_seq is None else at_seq
    point = db.execute(
        "SELECT seq FROM events WHERE coin=? AND seq<=? ORDER BY seq DESC LIMIT 1",
        (coin, min(at, end)),
    ).fetchone()
    if not point or (at_seq is not None and point[0] != at):
        raise ValueError("unknown sequence for this market")
    event = read(db, point[0] - 1, point[0])[0]
    data = event["data"]
    if event["kind"] == "gap":
        raise ValueError("no current book in this session")
    if data.get("bootstrap") or stamp(event, clock) is None:
        raise ValueError("bootstrap or untimed decision")
    if event["kind"] == "trade" and data.get("source") in (
        "node",
        "node-live",
        "oxford",
    ):
        raise ValueError("native execution is inside a block, select a block close")
    anchor = db.execute(
        "SELECT seq,kind FROM events WHERE coin=? AND seq<=? AND kind IN ('gap','book') ORDER BY seq DESC LIMIT 1",
        (coin, at),
    ).fetchone()
    if not anchor or anchor[1] == "gap":
        raise ValueError("no current book in this session")
    first = event if anchor[0] == event["seq"] else read(db, anchor[0] - 1, anchor[0])[0]
    # At a book close the arrival and decision have the identical prefix.
    checks = (first,) if first is event else (first, event)
    if not book(first["data"]) or stamp(first, clock) is None:
        raise ValueError("invalid or untimed arrival book")
    decision = stamp(event, clock)
    if clock == "exchange_ms" and first["data"].get("source") is not None:
        # Native books are block closes in block order. A book or decision stamped
        # before any earlier book of this market on the tape is not a causal
        # decision point (audit R5c). Compare full-precision stamps, and do not
        # reset at gaps: tapes recorded before node-live refused late blocks can
        # hold a reseed to earlier block times. Only books that share or pass the
        # millisecond can be later, so json_extract runs on few rows.
        for row in checks:
            if db.execute(
                """SELECT 1 FROM events WHERE coin=? AND seq<? AND kind='book'
               AND exchange_ms>=? AND coalesce(CAST(json_extract(payload,'$.ns') AS INTEGER),
               exchange_ms*1000000)>? LIMIT 1""",
                (coin, row["seq"], row["exchange_ms"], stamp(row, clock)),
            ).fetchone():
                raise ValueError("late arrival book or decision")
    if clock == "exchange_ms" and first["data"].get("source") is None:
        for row in checks:
            if db.execute(
                """SELECT 1 FROM events WHERE coin=? AND seq<? AND seq>coalesce(
               (SELECT max(seq) FROM events WHERE coin=? AND seq<? AND kind='gap'),0)
               AND exchange_ms>? AND coalesce(json_extract(payload,'$.bootstrap'),0)=0 LIMIT 1""",
                (coin, row["seq"], coin, row["seq"], row[clock]),
            ).fetchone():
                raise ValueError("late arrival book or decision")
    age = decision - stamp(first, clock)
    if (
        not 0 <= age <= tolerance * MS
        or not 0 <= event["recv"] - first["recv"] <= tolerance
    ):
        raise ValueError("stale book at decision")
    return event["seq"], first, decision


@_working_precision
def execute(
    db,
    coin,
    clock,
    end,
    side,
    quantity,
    fee_bps=0,
    limit=None,
    at_seq=None,
    slices=1,
    interval_ms=1000,
    tolerance_ms=500,
    *,
    latency_ms=0,
    execution_policy="asof",
    depletion="conservative",
):
    if clock not in ("exchange_ms", "recv") or side not in ("buy", "sell"):
        raise ValueError("invalid clock or side")
    if (
        any(type(x) is not int for x in (slices, interval_ms, tolerance_ms, latency_ms))
        or not 1 <= slices <= 10000
        or interval_ms <= 0
        or min(latency_ms, tolerance_ms) < 0
        or not isfinite(fee_bps)
        or execution_policy not in ("asof", "next")
        or depletion not in MODELS
    ):
        raise ValueError("invalid execution parameters")
    positive(quantity)
    target = dec(quantity)
    if limit is not None:
        positive(limit)
        limit = dec(limit)
    at, quote, decision = arrival(db, coin, clock, end, at_seq, tolerance_ms)
    data = quote["data"]
    mid = (dec(data["bids"][0][0]) + dec(data["asks"][0][0])) / 2
    # A single immediate walk has no subsequent inventory to reconcile.
    source = data.get("source") if slices > 1 else None
    # CLI snapshots use BEGIN. This inventory never escapes this call,
    # so a rollback between calls cannot resurrect a provisional parent.
    inv = Inventory(db, side, source, _pinned=db.in_transaction)
    models = {m: Scenario(m, inv, limit) for m in MODELS}
    legs = []
    missed = []
    i = 0
    step = interval_ms * MS
    lag = latency_ms * MS
    window = tolerance_ms * MS

    def due():
        return decision + i * step + lag

    def attempt(reason=None):
        nonlocal i
        qty = target * (i + 1) / slices - target * i / slices
        scheduled = decision + i * step
        arrival_time = due()
        observed = stamp(quote, clock)
        when = (
            arrival_time if execution_policy == "asof" else max(arrival_time, observed)
        )
        leg = {
            "slice": i + 1,
            "scheduled_ns": str(scheduled),
            "decision_ns": str(scheduled),
            "arrival_ns": str(arrival_time),
            "quantity": float(qty),
        }
        if reason is None and abs(observed - arrival_time) > window:
            reason = "stale" if observed < arrival_time else "late"
        if reason:
            missed.append(
                {
                    **leg,
                    "reason": reason,
                    "unfilled": float(qty),
                    "quote_ns": str(observed),
                    "execution_ns": None,
                    "realized_latency_ms": None,
                    "quote_age_ms": (arrival_time - observed) / MS,
                }
            )
        else:
            fills = {name: model.submit(qty) for name, model in models.items()}
            legs.append(
                {
                    **leg,
                    **fills[depletion],
                    "seq": quote["seq"],
                    "time_ms": when // MS,
                    "quote_ns": str(observed),
                    "execution_ns": str(when),
                    "quote_age_ms": (when - observed) / MS,
                    "realized_latency_ms": (when - scheduled) / MS,
                }
            )
        i += 1

    inv.observe(quote)
    # An earlier book can share the decision's timestamp. Only a decision
    # made on the close itself can use that close immediately under "next".
    if not lag and (execution_policy == "asof" or quote["seq"] == at):
        attempt()
    watermark = decision
    stop = None
    while i < slices and not stop:
        batch = read(db, at, end, coin, limit=512)
        if not batch:
            stop = "end_of_tape"
            break
        for row in batch:
            at = row["seq"]
            if row["kind"] == "gap":
                stop = "gap"
                break
            t = stamp(row, clock)
            if t is None and row["kind"] == "book":
                # The ladder changed, but its position relative to the next
                # arrival is unknown. Neither side of the update is safe.
                stop = "untimed_book"
                break
            if t is None or t < watermark or row["data"].get("bootstrap"):
                continue
            watermark = t
            # Only the watermark is used to release earlier as-of decisions.
            # No price, size or order change from this row has been applied yet.
            while i < slices and due() < t:
                if execution_policy == "asof":
                    attempt()
                elif t > due() + window or t >= due() + step:
                    attempt("missed_slot")
                else:
                    break
            if i == slices:
                break
            if row["kind"] != "book":
                continue
            if not book(row["data"]):
                stop = "invalid_book"
                break
            quote = row
            inv.observe(row)
            for model in models.values():
                model.reconcile()
            if t >= due():
                attempt()
            if i == slices:
                break
    while i < slices:
        attempt(stop)
    results = {k: m.summary(target, mid, fee_bps) for k, m in models.items()}
    costs = [r["cost_bps"] for r in results.values() if r["cost_bps"] is not None]
    return {
        "coin": coin,
        "decision_ms": decision // MS,
        "decision_ns": str(decision),
        "arrival_mid": float(mid),
        "side": side,
        "quantity": float(target),
        "fee_bps": fee_bps,
        **results[depletion],
        "execution_policy": execution_policy,
        "depletion": depletion,
        "latency_ms": latency_ms,
        "inventory": ("price" if not source else "mixed" if inv.residual else "order"),
        "scenarios": results,
        "filled_range": [
            min(r["filled"] for r in results.values()),
            max(r["filled"] for r in results.values()),
        ],
        "cost_range_bps": [min(costs), max(costs)] if costs else None,
        "skipped_slices": len(missed),
        "missed": missed,
        "stop": stop,
        "legs": legs,
    }
