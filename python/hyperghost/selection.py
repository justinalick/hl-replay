"""Quantity and economics of the Rust masked holdout. No wallet lookups."""

from __future__ import annotations

import csv
import io
import json
from bisect import bisect_left, bisect_right
from collections import Counter, defaultdict
from math import isclose
from pathlib import Path

from .execution import benchmark
from .research import _duration_ns


def _score(trace, horizon_ms, allocation, clock, model, fee_bps):
    horizon_ns = _duration_ns(horizon_ms, "horizon")
    times = [p[0] for p in trace["marks"]]
    mids = [p[1] for p in trace["marks"]]
    div = trace["divisor"]
    groups = defaultdict(Counter)
    attempts = {o["oid"]: o for o in trace["orders"] if not o["excluded"]}
    if (
        allocation not in ("fifo", "proportional")
        or clock not in ("after", "asof")
        or model not in ("exact", "predicted")
        or not horizon_ns
    ):
        raise ValueError("invalid scoring options")

    # The native divisor is a power of ten serialized as a float.
    # Integer division rounds once, even for totals beyond 2**53.
    if div == int(div):
        div = int(div)

    def credit(bucket, q, p, sign, t, ratio=None, *, lots=0):
        if not q:
            return
        # Keep whole fills in tick-lots (half-tick-lots for gains)
        # through aggregation. Dividing each print separately can turn
        # an offsetting trade or a split twin fill into a fictitious gain.
        acc = groups[bucket]
        # Proportional shares can be fractional at the print level.
        # Count the matched and residual lots once per order instead.
        acc["lots"] += q if ratio is None else lots
        acc["quote"] += p * q
        target = t + horizon_ns
        j = (
            bisect_left(times, target)
            if clock == "after"
            else bisect_right(times, target) - 1
        )
        if target > times[-1] or j < 0 or mids[j] is None:
            acc["missing_quote"] += p * q
            return
        # Native marks are integer bid + ask. Subtract in half-ticks
        # before conversion so a wide price cannot hide a small move.
        pnl = sign * (mids[j] - 2 * p) * q
        acc["marked"] += q * p
        # A fractional allocation, even one with zero profit, must not
        # turn the integer subtotal into a float before timing is netted.
        if ratio is None:
            acc["gross"] += pnl
        else:
            numerator, denominator = ratio
            # Multiply by the half-tick move before rounding a fractional
            # share. Keep the large integral component out of float sums.
            gain = sign * (mids[j] - 2 * p) * numerator
            # Split the magnitude so a tiny negative remainder never
            # rounds through -1 plus a fraction indistinguishable from 1.
            direction = -1 if gain < 0 else 1
            whole, part = divmod(abs(gain), denominator)
            acc["gross"] += direction * whole
            if part:
                acc["partial_gross"] += direction * part / denominator
        acc["profit"] += max(0, pnl)
        acc["loss"] += max(0, -pnl)
        i = bisect_left(times, t)
        if i and mids[i - 1] and mids[i]:
            acc["entry"] += sign * (mids[i - 1] - 2 * p) * q
            acc["within"] += sign * (mids[i] - mids[i - 1]) * q
            acc["drift"] += sign * (mids[j] - mids[i]) * q
            acc["decomposed_quote"] += q * p

    for source in ("actual", "predicted"):
        seen = Counter()
        for oid, t, p, q, _ in trace[source]:
            if oid not in attempts:
                continue
            o = attempts[oid]
            if source == "actual" or model == "predicted":
                cap = min(o["actual"], o[model])
                matched = (
                    min(q, max(0, cap - seen[oid]))
                    if allocation == "fifo"
                    else q * cap / o[source]
                )
                credit(source, q, p, o["sign"], t)
                credit(
                    "captured" if source == "actual" else "sim_matched",
                    matched,
                    p,
                    o["sign"],
                    t,
                    (q * cap, o[source]) if allocation == "proportional" else None,
                    lots=cap if oid not in seen else 0,
                )
                credit(
                    "missed" if source == "actual" else "excess",
                    q - matched,
                    p,
                    o["sign"],
                    t,
                    (q * (o[source] - cap), o[source]) if allocation == "proportional" else None,
                    lots=(o[source] - cap) if oid not in seen else 0,
                )
            seen[oid] += q
        if any(seen[i] != o[source] for i, o in attempts.items()):
            raise ValueError("print totals disagree with native holdout")
    result = {}
    for name in ["actual", "captured", "missed"] + (
        ["predicted", "sim_matched", "excess"] if model == "predicted" else []
    ):
        g = groups[name]
        row = result[name] = {"lots": g["lots"]}
        for key in ("quote", "marked", "missing_quote", "decomposed_quote"):
            row[key] = g[key] / div
        gross = g["gross"] + g["partial_gross"]
        row["gross"] = gross / (2 * div) if g["marked"] else None
        for key in ("profit", "loss"):
            row[key] = g[key] / (2 * div) if g["marked"] else None
        for key in ("entry", "within", "drift"):
            row[key] = g[key] / (2 * div) if g["decomposed_quote"] else None
        row["fees"] = row["marked"] / 10000 * fee_bps if g["marked"] else None
        row["gross_bps"] = 5000 * gross / g["marked"] if g["marked"] else None
    for key in ("profit", "loss"):
        result["missed_" + key + "_share"] = (
            groups["missed"][key] / groups["actual"][key]
            if groups["actual"][key]
            else None
        )
    if model == "predicted" and not any(g["missing_quote"] for g in groups.values()):
        sim, captured = groups["sim_matched"], groups["captured"]
        timing = sim["gross"] - captured["gross"]
        timing += sim["partial_gross"] - captured["partial_gross"]
        result["gross_error"] = {
            "timing": timing / (2 * div),
            "excess": result["excess"]["gross"] or 0.0,
            "omission": -(result["missed"]["gross"] or 0.0),
        }
    return result


def audit(
    replay,
    *,
    count=20000,
    seed=0,
    horizons=(100, 500, 1000, 5000, 10000, 60000),
    allocation="fifo",
    clock="after",
    model="predicted",
    fee_bps=0,
    include_trace=False,
    breakdown_ms=None,
):
    """Signed maker markouts in quote units. Exact-position arm has no simulated clock."""
    if count <= 0 or not horizons:
        raise ValueError("need a positive sample and horizons")
    data = json.loads(
        replay._session.holdout_json(
            seed, count, getattr(replay, "_unknown_is_cancel", False)
        )
    )
    rows = data["orders"]
    if len(rows) != min(count, data["eligible"]):
        raise ValueError("incomplete sample")
    result = {
        "schema": 1,
        "market": replay._coin,
        "eligible": data["eligible"],
        "same_block": data["same_block"],
        "sampled": len(rows),
        "seed": seed,
        "model": model,
        "clock": clock,
        "allocation": allocation,
        "fee_bps": fee_bps,
        "coverage": Counter(o["excluded"] or "included" for o in rows),
        "states": Counter(o["status"] for o in rows),
        "horizons_ms": {
            str(h): _score(data, h, allocation, clock, model, fee_bps) for h in horizons
        },
    }
    if breakdown_ms is not None:
        strata = defaultdict(list)
        for o in rows:
            side = "bid" if o["sign"] == 1 else "ask"
            position = "front" if o["ahead"] == 0 else "behind"
            strata[f"{side}/{o['tif']}/{position}"].append(o)
        result["breakdown_ms"] = breakdown_ms
        result["strata"] = {
            key: {
                "sampled": len(items),
                "excluded": sum(bool(o["excluded"]) for o in items),
                "score": _score(
                    dict(data, orders=items),
                    breakdown_ms,
                    allocation,
                    clock,
                    model,
                    fee_bps,
                ),
            }
            for key, items in sorted(strata.items())
        }
    if include_trace:
        result["trace"] = data
    return result


def score_hour(directory, label):
    """Only score a pinned Oxford triple. Return deviations from published volumes."""
    import hashlib

    from . import OxfordReplay

    entries = [
        r
        for r in csv.DictReader(io.StringIO(benchmark("inputs")))
        if r["label"] == label
    ]
    if len(entries) != 3:
        raise ValueError("unknown hour")
    files = []
    for row in entries:
        path = Path(directory) / row["extract"]
        digest = hashlib.sha256()
        with path.open("rb") as f:
            for chunk in iter(lambda: f.read(1048576), b""):
                digest.update(chunk)
        if digest.hexdigest() != row["sha256_of_extract"]:
            raise ValueError("extract digest mismatch")
        files.append(path)
    seed = 0xCBF29CE484222325
    for c in f"hl-replay-fidelity:{label}".encode():
        seed = ((seed ^ c) * 0x100000001B3) % (1 << 64)
    base = next(
        r for r in csv.DictReader(io.StringIO(benchmark())) if r["label"] == label
    )
    result = audit(OxfordReplay(*files, coin=base["coin"]), seed=seed)
    fields = ("actual", "predicted")
    values = {k: result["horizons_ms"]["1000"][k]["quote"] for k in fields}
    return {
        "label": label,
        "hours_scored": 1,
        "expected": {k: float(base[k]) for k in fields},
        "reproduces": result["sampled"] == 20000
        and all(
            isclose(values[k], float(base[k]), abs_tol=0.00001, rel_tol=0)
            for k in fields
        ),
        "result": result,
    }
