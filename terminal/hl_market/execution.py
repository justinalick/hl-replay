"""Counterfactual taker sweeps of observed books. Never submits an order."""

from decimal import Decimal
from math import isfinite

from .quality import book, positive
from .store import read


def walk(data, side, quantity, limit=None):
    positive(quantity)
    remaining = Decimal(str(quantity))
    cap = None if limit is None else Decimal(str(positive(limit)))
    buy = side == "buy"
    fills = []
    for px, sz in data["asks" if buy else "bids"]:
        p = Decimal(str(px))
        if cap is not None and (p > cap if buy else p < cap):
            break
        take = min(remaining, Decimal(str(sz)))
        fills.append((p, take))
        remaining -= take
        if not remaining:
            break
    return fills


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
):
    if clock not in ("exchange_ms", "recv"):
        raise ValueError("invalid clock")
    if (
        side not in ("buy", "sell")
        or not 1 <= slices <= 10000
        or interval_ms <= 0
        or tolerance_ms < 0
        or not isfinite(fee_bps)
    ):
        raise ValueError("invalid side, schedule or tolerance")
    target = Decimal(str(positive(quantity)))
    if limit is not None:
        positive(limit)
    at = end if at_seq is None else at_seq
    if (
        at_seq is not None
        and not db.execute(
            "SELECT 1 FROM events WHERE seq=? AND coin=? AND seq<=?", (at, coin, end)
        ).fetchone()
    ):
        raise ValueError("unknown sequence for this market")
    # Read the most recent observation before the decision, including breaks.
    anchor = db.execute(
        "SELECT seq,kind FROM events WHERE coin=? AND seq<=? AND kind IN ('gap','book') ORDER BY seq DESC LIMIT 1",
        (coin, at),
    ).fetchone()
    if not anchor or anchor[1] == "gap":
        raise ValueError("no current book in this session")
    first = read(db, anchor[0] - 1, anchor[0])[0]
    b = book(first["data"])
    if not b or first[clock] is None:
        raise ValueError("invalid or untimed arrival book")
    decision = db.execute(
        f"SELECT max({clock}) FROM events WHERE coin=? AND seq BETWEEN ? AND ?",
        (coin, anchor[0], at),
    ).fetchone()[0]
    if decision - first[clock] > tolerance_ms:
        raise ValueError("stale book at decision")
    mid = Decimal(str(b["mid"]))
    total = cost = Decimal(0)
    legs = []

    def submit(row, index):
        nonlocal total, cost
        qty = target * (index + 1) / slices - target * index / slices
        fills = walk(row["data"], side, qty, limit)
        amount = sum((q for p, q in fills), Decimal(0))
        usd = sum((p * q for p, q in fills), Decimal(0))
        total += amount
        cost += usd
        legs.append(
            {
                "slice": index + 1,
                "seq": row["seq"],
                "time_ms": row[clock],
                "filled": float(amount),
                "vwap": float(usd / amount) if amount else None,
                "levels": len(fills),
                "worst_px": float(fills[-1][0]) if fills else None,
            }
        )

    submit(first, 0)
    cursor = at
    i = 1
    stop = None
    while i < slices and not stop:
        rows = read(db, cursor, end, coin)
        if not rows:
            stop = "end_of_tape"
            break
        for row in rows:
            cursor = row["seq"]
            if row["kind"] == "gap":
                stop = "gap"
                break
            if row["kind"] != "book":
                continue
            if not book(row["data"]):
                stop = "invalid_book"
                break
            t = row[clock]
            if t is None or t < decision + i * interval_ms:
                continue
            # Never sweep the same snapshot twice. Skip missed schedule slots.
            i = max(i, min((t - decision) // interval_ms, slices - 1))
            if t <= decision + i * interval_ms + tolerance_ms:
                submit(row, i)
            i += 1
            if i >= slices:
                break
    vwap = cost / total if total else None
    slippage = (
        (1 if side == "buy" else -1) * float((vwap / mid - 1) * 10000)
        if total
        else None
    )
    return {
        "coin": coin,
        "decision_ms": decision,
        "arrival_mid": float(mid),
        "side": side,
        "quantity": float(target),
        "filled": float(total),
        "unfilled": float(max(0, target - total)),
        "vwap": float(vwap) if total else None,
        "slippage_bps": slippage,
        "fee_bps": fee_bps,
        "fee_usd": float(cost) * fee_bps / 10000,
        "cost_bps": slippage + fee_bps if total else None,
        "skipped_slices": slices - len(legs),
        "stop": stop,
        "legs": legs,
    }
