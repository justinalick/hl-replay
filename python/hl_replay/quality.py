"""P2.10 Measure HIP-3 spread, coverage and executable depth"""

from __future__ import annotations

from bisect import bisect_right
from collections import Counter
from math import isfinite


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
