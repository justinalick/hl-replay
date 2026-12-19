"""Paired, single-intent experiments using the native simulator."""

from __future__ import annotations

from collections import Counter
from decimal import Decimal
from math import isfinite


def compare(
    replay,
    *,
    side,
    size,
    limit,
    start,
    deadline,
    latency=1,
    slices=2,
    maker_bps=0,
    taker_bps=0,
    impact=True,
):
    """Decision and deadline are zero-based coin-active block indices."""
    b = replay.top_of_book()
    if (
        side not in ("buy", "sell")
        or not all(isfinite(x) and x > 0 for x in (size, limit))
        or latency < 1
        or slices < 1
        or start < 0
        or deadline >= len(b)
        or deadline - start < max(3 * latency, latency + slices - 1)
    ):
        raise ValueError(
            "invalid intent or insufficient time for cancellation and fallback"
        )
    sign = 1 if side == "buy" else -1
    direction = "bid" if sign == 1 else "ask"

    def mid(i):
        x, y = b["bid_px_0"][i], b["ask_px_0"][i]
        if not x or not y or x >= y:
            raise ValueError("missing decision or deadline mid")
        return (x + y) / 2

    initial, final = mid(start), mid(deadline)
    parent = Decimal(str(size))
    slice_times = {
        start + (deadline - latency - start) * i // max(1, slices - 1)
        for i in range(slices)
    }
    rows = []

    class Policy:
        def __init__(self, arm):
            self.arm = arm
            self.remaining = parent
            self.dust = 0

        def on_start(self, ctx):
            pass

        def on_block(self, ctx):
            i = ctx.block
            if i < start or i > deadline:
                return
            for _, _, q, _ in ctx.fills:
                self.remaining -= Decimal(str(q))
            if self.remaining <= 0:
                return
            if self.arm == "slices":
                if i in slice_times:
                    ctx.submit(direction, limit, float(parent / slices), "ioc")
                return
            if self.arm == "ioc":
                if i == start:
                    ctx.submit(direction, limit, size, "ioc")
                return
            cancel = (
                deadline - latency if self.arm == "passive" else deadline - 2 * latency
            )
            if i == cancel:
                for oid in ctx.open:
                    ctx.cancel(oid)
            if i == start:
                touch = ctx.best_bid if sign == 1 else ctx.best_ask
                if touch and not ctx.open:
                    px = min(limit, touch) if sign == 1 else max(limit, touch)
                    if px * float(self.remaining) >= 10:
                        ctx.submit(direction, px, float(self.remaining), "alo")
                    else:
                        self.dust += 1
            if self.arm == "fallback" and i == deadline - latency and not ctx.open:
                if limit * float(self.remaining) >= 10:
                    ctx.submit(direction, limit, float(self.remaining), "ioc")
                else:
                    self.dust += 1

    arms = [("ioc", 0), ("slices", 0), ("fallback", 0), ("passive", 0)]
    for arm, rate in arms:
        strategy = Policy(arm)
        sim = replay.simulate(
            strategy,
            latency=latency,
            impact=impact,
            maker_fee=maker_bps / 10000,
            taker_fee=taker_bps / 10000,
        )
        fills = [x for x in sim.fills.to_dicts() if x["block"] <= deadline]
        if any(sign * (x["px"] - limit) > 0 for x in fills):
            raise ValueError("price protection failed")
        filled = sum((Decimal(str(x["sz"])) for x in fills), Decimal(0))
        if filled > parent:
            raise ValueError("overfill")
        gross = sum(x["px"] * x["sz"] for x in fills)
        fees = sum(
            x["px"]
            * x["sz"]
            * (maker_bps if x["liquidity"] == "maker" else taker_bps)
            / 10000
            for x in fills
        )
        placement = sim.alo_priority_fees
        execution = sign * (gross - float(filled) * initial)
        residual = float(parent - filled)
        opportunity = sign * residual * (final - initial)
        total = execution + fees + placement + opportunity
        rows.append(
            {
                "policy": arm,
                "rate_bps": rate,
                "filled": float(filled),
                "residual": residual,
                "vwap": gross / float(filled) if filled else None,
                "completion_block": fills[-1]["block"] if not residual else None,
                "execution": execution,
                "trading_fees": fees,
                "placement": placement,
                "opportunity": opportunity,
                "shortfall": total,
                "shortfall_bps": 10000 * total / (initial * size),
                "dust_skips": strategy.dust,
                "submitted": sim.orders.height,
                "terminal_states": Counter(sim.orders["status"]),
                "deadline_markout": sign * (float(filled) * final - gross),
            }
        )
    baseline = rows[3]
    for row in rows:
        benefit = baseline["shortfall"] - row["shortfall"]
        row["benefit_vs_passive_per_million"] = benefit * 1e6 / (initial * size)
        row["extra_size"] = row["filled"] - baseline["filled"]
    return {
        "market": replay._coin,
        "side": side,
        "size": size,
        "limit": limit,
        "decision_mid": initial,
        "deadline_mid": final,
        "start": start,
        "deadline": deadline,
        "latency": latency,
        "impact": impact,
        "rows": rows,
    }


def paired(replay, windows, **options):
    """Repeat the same arms on matched decision/deadline pairs. Nearest-rank quantiles."""
    from math import ceil

    if not windows:
        raise ValueError("no windows")
    runs = [compare(replay, start=a, deadline=b, **options) for a, b in windows]
    summary = []
    for arm in zip(*(run["rows"] for run in runs)):
        worst = sorted(
            range(len(arm)), key=lambda i: arm[i]["shortfall_bps"], reverse=True
        )
        values = sorted(x["shortfall_bps"] for x in arm)
        summary.append(
            {
                "policy": arm[0]["policy"],
                "rate_bps": arm[0]["rate_bps"],
                "median_bps": values[ceil(len(values) * 0.5) - 1],
                "p95_bps": values[ceil(len(values) * 0.95) - 1],
                "incomplete_share": sum(x["residual"] > 0 for x in arm) / len(arm),
                "worst_window_indices": worst[:5],
            }
        )
    return {"runs": runs, "summary": summary}
