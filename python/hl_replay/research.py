"""Single-market diagnostics. Timestamps are source times, never receipt times."""

from __future__ import annotations

from bisect import bisect_right
from collections import Counter
from itertools import groupby
from math import isfinite
from pathlib import Path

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


def explain_order(replay, oid, *, cancel_ns=None):
    """Trace one exchange ID. cancel_ns must already be mapped onto exchange time."""
    events = replay.events()
    rows = events.filter(pl.col("oid") == oid).to_dicts()
    if not rows:
        return {"market": replay._coin, "matched": False}
    if sum(r["kind"] == "add" for r in rows) > 1:
        raise ValueError("ambiguous order generation")
    first = rows[0]
    prior = replay.book_at(time_ns=first["ts_ns"] - 1)
    live = dict(zip(prior["oid"], prior["sz"]))
    qty = live.get(oid, 0)
    filled = 0
    for e in rows:
        after = e["size_after"] or 0
        if e["kind"] == "fill" or e["remove_reason"] == "fill":
            e["executed"] = qty - after
            filled += qty - after
            if cancel_ns is not None:
                e["cancel_relation"] = (
                    "same_clock_tick"
                    if cancel_ns == e["ts_ns"]
                    else (
                        "sent_before_print"
                        if cancel_ns < e["ts_ns"]
                        else "sent_after_print"
                    )
                )
        qty = after
        q = replay.book_at(time_ns=e["ts_ns"]).filter(pl.col("oid") == oid)
        e["ahead_end_of_timestamp"] = q["size_ahead"][0] if len(q) else None
    return {
        "market": replay._coin,
        "matched": True,
        "events": rows,
        "filled": filled,
        "remaining": qty,
        "cancel_effective_ns": next(
            (x["ts_ns"] for x in rows if x["remove_reason"] == "cancel"), None
        ),
        "causal_claim": None,
    }


def tables(replay, *, horizon_ms=1000, tolerance_ms=500, output=None):
    """Separate observable features from forward labels. A late or missing mark is null."""
    if horizon_ms <= 0 or tolerance_ms < 0:
        raise ValueError("bad horizon")
    b = replay.top_of_book()
    ev = replay.events()
    if not len(b) or b["ts_ns"].n_unique() != len(b):
        raise ValueError("need unique block times")
    # Lookup the prior size for a terminal fill, including initial checkpoint orders.
    seed = replay.book_at(time_ns=ev["ts_ns"][0] - 1).select(
        "oid", pl.col("sz").alias("seed")
    )
    ev = ev.with_columns(pl.col("size_after").shift().over("oid").alias("prior")).join(
        seed, on="oid", how="left"
    )
    flow = ev.group_by("ts_ns").agg(
        pl.col("seq").max().alias("last_seq"),
        pl.col("height").max(),
        (
            pl.when(pl.col("side") == "ask").then(1).otherwise(-1)
            * pl.when(pl.col("kind") == "fill")
            .then(pl.col("size_before") - pl.col("size_after"))
            .when(pl.col("remove_reason") == "fill")
            .then(pl.coalesce("prior", "seed"))
            .otherwise(0)
        )
        .sum()
        .alias("signed_taker_size"),
    )
    bid, ask = pl.col("bid_px_0"), pl.col("ask_px_0")
    x, y = pl.col("bid_sz_0"), pl.col("ask_sz_0")
    f = (
        b.join(flow, on="ts_ns")
        .sort("block")
        .with_columns(
            pl.lit(replay._coin).alias("market"),
            pl.when(ask > bid).then((bid + ask) / 2).alias("mid"),
            pl.when(x + y > 0).then((x - y) / (x + y)).alias("imbalance"),
            pl.col("ts_ns").cast(pl.Int64),
        )
    )
    f = f.with_columns(((ask - bid) * 10000 / pl.col("mid")).alias("spread_bps"))
    labels = (
        f.select(
            "market",
            "block",
            "ts_ns",
            "mid",
            (pl.col("ts_ns") + 1_000_000 * horizon_ms).alias("target_ns"),
        )
        .join_asof(
            f.select(
                pl.col("ts_ns").alias("mark_ns"), pl.col("mid").alias("future_mid")
            ),
            left_on="target_ns",
            right_on="mark_ns",
            strategy="forward",
            tolerance=tolerance_ms * 1_000_000,
        )
        .with_columns(
            ((pl.col("future_mid") / pl.col("mid") - 1) * 10000).alias("return_bps")
        )
    )
    if output:
        path = Path(output)
        path.mkdir(parents=True, exist_ok=False)
        f.write_parquet(path / "features.parquet")
        labels.write_parquet(path / "labels.parquet")
    return f, labels


def quality(replay, *, budget, reference=(), max_age_ms=1000, multiplier=1, samples=10):
    """Time-weighted BBO and fixed-clock buy capacity. Reference prices in quote per unit."""
    if not all(
        isfinite(v) and v > 0 for v in (budget, multiplier, samples, max_age_ms)
    ):
        raise ValueError("bad quality options")
    rows = replay.top_of_book().to_dicts()
    if len(rows) < 2:
        raise ValueError("insufficient history")
    ref_times = [r["ts_ns"] for r in reference]
    if ref_times != sorted(set(ref_times)):
        raise ValueError("reference must be strictly ordered")
    first, last = rows[0]["ts_ns"], rows[-1]["ts_ns"]
    durations = Counter()
    spread = 0
    for a, b in zip(rows, rows[1:]):  # noqa: RUF007 - Python 3.9
        dt = b["ts_ns"] - a["ts_ns"]
        x, y = a["bid_px_0"], a["ask_px_0"]
        if x and y and y > x:
            used = min(dt, max_age_ms * 1000000)
            spread += used * 20000 * (y - x) / (x + y)
            durations["valid"] += used
            durations["stale"] += dt - used
        else:
            durations["invalid"] += dt
    observations = []
    for i in range(samples):
        t = first + (last - first) * i // samples
        cost = replay.cost("buy", time_ns=t, quote_budget=budget)
        j = bisect_right(ref_times, t) - 1
        r = reference[j] if j >= 0 else None
        age = t - ref_times[j] if r else None
        status = (
            "absent"
            if not r
            else "closed"
            if r.get("closed")
            else "stale"
            if age > max_age_ms * 1000000
            else "valid"
            if r.get("px", 0) > 0
            else "invalid"
        )
        basis = (
            10000 * (float(cost["mid"]) / (r["px"] * multiplier) - 1)
            if status == "valid" and cost["mid"]
            else None
        )
        observations.append(
            {
                "time_ns": t,
                "reference_state": status,
                "reference_age_ns": age,
                "basis_bps": basis,
                "cost": cost,
            }
        )
    return {
        "market": replay._coin,
        "budget": budget,
        "multiplier": multiplier,
        "duration_ns": last - first,
        "coverage_ns": dict(durations),
        "spread_bps": spread / durations["valid"] if durations["valid"] else None,
        "observations": observations,
    }
