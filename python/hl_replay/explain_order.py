"""P1.5 Trace an exchange order and cancel timing"""

from __future__ import annotations

import polars as pl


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
