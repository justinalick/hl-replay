"""P1.4 Measure retained depth and replenishment separately"""

from __future__ import annotations

from collections import Counter
from itertools import groupby

import polars as pl


def _cohort(initial, events, start, end):
    original = dict(initial)
    live = dict(initial)
    departed = Counter()
    recovery = {}
    low = set()
    total = sum(initial.values())
    for t, batch in groupby(events, key=lambda x: x["ts_ns"]):
        if t > end:
            break
        for e in batch:
            oid = e["oid"]
            new = e["size_after"] or 0
            if e["kind"] == "add":
                original.pop(oid, None)
            before = original.get(oid, 0)
            left = min(before, new)
            if before > left:
                reason = e["remove_reason"] or e["kind"]
                departed[reason] += before - left
                original[oid] = left
            live[oid] = new
        depth = sum(live.values())
        for pct in (50, 90):
            if depth * 100 < total * pct:
                low.add(pct)
            elif pct in low:
                recovery.setdefault(pct, t - start)
    retained = sum(original.values())
    return {
        "initial": total,
        "remaining": retained,
        "new_depth": sum(live.values()) - retained,
        "departed": dict(departed),
        "survival": retained / total if total else None,
        "recovery_ns": {str(p): recovery.get(p) for p in sorted(low)},
    }


def survival(replay, *, time_ns, side, limit, horizon_ms=1000, size=None):
    """Freeze all displayed orders executable within an absolute cap at observation."""
    if side not in ("buy", "sell") or limit <= 0 or horizon_ms <= 0:
        raise ValueError("bad cohort")
    end = time_ns + horizon_ms * 1_000_000
    ev = replay.events()
    if not len(ev) or time_ns < ev["ts_ns"][0] or time_ns > ev["ts_ns"][-1]:
        raise ValueError("outside tape")
    band = (
        (pl.col("side") == "ask") & (pl.col("px") <= limit)
        if side == "buy"
        else (pl.col("side") == "bid") & (pl.col("px") >= limit)
    )
    book = replay.book_at(time_ns=time_ns).filter(band)
    initial = dict(zip(book["oid"], book["sz"]))
    events = ev.filter(band & (pl.col("ts_ns") > time_ns) & (pl.col("ts_ns") <= end))
    out = _cohort(initial, events.iter_rows(named=True), time_ns, end)
    out.update(
        market=replay._coin,
        time_ns=time_ns,
        end_ns=min(end, ev["ts_ns"][-1]),
        censored=end > ev["ts_ns"][-1],
    )
    if size is not None and not out["censored"]:
        out["later"] = replay.cost(side, time_ns=end, size=size, limit=limit)
        out["uncapped"] = replay.cost(side, time_ns=end, size=size)
    return out
