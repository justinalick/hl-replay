"""Paired, single-intent experiments using the native simulator."""

from __future__ import annotations

from collections import Counter
from decimal import Decimal
from math import isfinite
from operator import index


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
    rates=None,
    priority_bps=(),
):
    """Decision and deadline are zero-based coin-active block indices."""
    return _compare(
        replay, lambda: replay.top_of_book(), side=side, size=size, limit=limit,
        start=start, deadline=deadline, latency=latency, slices=slices,
        maker_bps=maker_bps, taker_bps=taker_bps, impact=impact, rates=rates,
        priority_bps=priority_bps,
    )


def _compare(
    replay,
    book,
    /,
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
    rates=None,
    priority_bps=(),
):
    """Decision and deadline are zero-based coin-active block indices."""
    for name, value in (("size", size), ("limit", limit),
                        ("start", start), ("deadline", deadline), ("latency", latency),
                        ("maker_bps", maker_bps), ("taker_bps", taker_bps)):
        if isinstance(value, bool) or getattr(getattr(value, "dtype", None), "kind", None) == "b":
            raise ValueError(f"{name} must be numeric, not a boolean")
    if isinstance(slices, bool) or getattr(getattr(slices, "dtype", None), "kind", None) == "b":
        raise ValueError("slices must be a positive integer")
    # Snapshot integer-like clocks before arithmetic. A fixed-width
    # (deadline - latency - start) * i can wrap and merge slice times.
    def block(name, value):
        try:
            return index(value)
        except TypeError as exc:
            raise ValueError(f"{name} must be an integer") from exc

    start = block("start", start)
    deadline = block("deadline", deadline)
    latency = block("latency", latency)
    try:
        slices = index(slices)
    except TypeError as exc:
        raise ValueError("slices must be a positive integer") from exc
    # The extra repost window depends on the rates, even for an empty iterator.
    priority_bps = () if priority_bps is None else tuple(priority_bps)
    b = book()
    if (
        side not in ("buy", "sell")
        or not all(isfinite(x) and x > 0 for x in (size, limit))
        or latency < 1
        or slices < 1
        or start < 0
        or deadline >= len(b)
        or deadline - start
        < max((4 if priority_bps else 3) * latency, latency + slices - 1)
    ):
        raise ValueError(
            "invalid intent or insufficient time for cancellation and fallback"
        )
    if not isfinite(maker_bps) or not isfinite(taker_bps):
        raise ValueError("expected finite policy fees")
    maker_bps, taker_bps = float(maker_bps), float(taker_bps)
    if priority_bps and rates is None:
        raise ValueError("priority requires verified replica rates")
    sign = 1 if side == "buy" else -1
    direction = "bid" if sign == 1 else "ask"

    def mid(i):
        x, y = b["bid_px_0"][i], b["ask_px_0"][i]
        if not x or not y or x >= y:
            raise ValueError("missing decision or deadline mid")
        return (x + y) / 2

    initial, final = mid(start), mid(deadline)
    # Match the simulator's accepted parent before subtracting fills or
    # normalizing shortfall. A near-grid float may lie on either side.
    lots, decimals = replay._session.size_units(size)
    if lots % slices:
        raise ValueError("size in lots must be divisible by slices, try slices=1")
    scale = 10**decimals

    def quantity(count):
        value = count / scale
        # At extreme sizes adjacent lot counts can map to the same float.
        if replay._session.size_units(value)[0] != count:
            raise ValueError("cannot submit this lot count exactly")
        return value

    # Price protection and JSON reporting use the simulator's scalar types.
    size = quantity(lots)
    limit = float(limit)
    slice_size = quantity(lots // slices)
    slice_times = {
        start + (deadline - latency - start) * i // max(1, slices - 1)
        for i in range(slices)
    }
    rows = []

    class Policy:
        def __init__(self, arm):
            self.arm = arm
            self.remaining = lots
            self.dust = 0

        def on_start(self, ctx):
            pass

        def on_block(self, ctx):
            i = ctx.block
            if i < start or i > deadline:
                return
            self.remaining -= ctx._filled_lots
            if self.remaining < 0:
                raise ValueError("overfill")
            if self.remaining == 0:
                return
            if self.arm == "slices":
                if i in slice_times:
                    ctx.submit(direction, limit, slice_size, "ioc")
                return
            if self.arm == "ioc":
                if i == start:
                    ctx.submit(direction, limit, size, "ioc")
                return
            cancel = (
                deadline - latency if self.arm == "passive" else deadline - 2 * latency
            )
            if self.arm == "repost":
                cancel = deadline - 3 * latency
            if i == cancel or (self.arm == "repost" and i == deadline - latency):
                for oid in ctx.open:
                    ctx.cancel(oid)
            if i == start or (self.arm == "repost" and i == deadline - 2 * latency):
                touch = ctx.best_bid if sign == 1 else ctx.best_ask
                if touch and not ctx.open:
                    px = min(limit, touch) if sign == 1 else max(limit, touch)
                    remaining = quantity(self.remaining)
                    if px * remaining >= 10:
                        ctx.submit(direction, px, remaining, "alo")
                    else:
                        self.dust += 1
            if self.arm == "fallback" and i == deadline - latency and not ctx.open:
                remaining = quantity(self.remaining)
                if limit * remaining >= 10:
                    ctx.submit(direction, limit, remaining, "ioc")
                else:
                    self.dust += 1

    arms = [("ioc", 0), ("slices", 0), ("fallback", 0), ("passive", 0)]
    if priority_bps:
        arms += [("repost", 0)] + [("passive", v) for v in priority_bps]
    for arm, rate in arms:
        if isinstance(rate, Decimal) and rate.is_finite():
            # round(Decimal, 4) uses the caller's precision and traps.
            # Only nonzero digits below the four-place grid matter.
            _, digits, exponent = rate.as_tuple()
            if exponent < -4 and any(digits[exponent + 4:]):
                raise ValueError("invalid priority rate")
            rate = float(rate)
        dtype = getattr(rate, "dtype", None)
        if getattr(dtype, "kind", None) == "f" and dtype.itemsize < 8 and isfinite(rate):
            # Use the fee grid that the simulator charges, without scaling
            # in half precision. Reject values that cannot round-trip.
            grid = round(float(rate) * 10_000) / 10_000
            if dtype.type(grid) != rate:
                raise ValueError("invalid priority rate")
            rate = grid
        if (isinstance(rate, bool) or getattr(getattr(rate, "dtype", None), "kind", None) == "b"
                or not isfinite(rate) or rate < 0 or round(rate, 4) != rate):
            raise ValueError("invalid priority rate")
        # Simulate and report the same scalar, including in the break-even calculation.
        rate = float(rate)
        strategy = Policy(arm)
        sim = replay.simulate(
            strategy,
            latency=latency,
            impact=impact,
            maker_fee=maker_bps / 10000,
            taker_fee=taker_bps / 10000,
            alo_rates=rates,
            alo_rate_bps=rate,
        )
        fills = [x for x in sim.fills.to_dicts() if x["block"] <= deadline]
        if any(sign * (x["px"] - limit) > 0 for x in fills):
            raise ValueError("price protection failed")
        # The runner calls on_block after every step, including the deadline.
        # Never reconstruct exact lots from the rounded public fill frame.
        filled = (lots - strategy.remaining) / scale
        gross = sum(x["px"] * x["sz"] for x in fills)
        fees = sum(
            x["px"]
            * x["sz"]
            * (maker_bps if x["liquidity"] == "maker" else taker_bps)
            / 10000
            for x in fills
        )
        placement = sim.alo_priority_fees
        execution = sign * (gross - filled * initial)
        residual = strategy.remaining / scale
        opportunity = sign * residual * (final - initial)
        before_placement = execution + fees + opportunity
        total = before_placement + placement
        rows.append(
            {
                "policy": arm,
                "rate_bps": rate,
                "filled": filled,
                "residual": residual,
                "vwap": gross / filled if filled else None,
                "completion_block": fills[-1]["block"] if not residual else None,
                "execution": execution,
                "trading_fees": fees,
                "placement": placement,
                "opportunity": opportunity,
                "shortfall": total,
                "shortfall_before_placement": before_placement,
                "shortfall_bps": 10000 * total / (initial * size),
                "jumped": sum(v or 0 for v in sim.orders["priority_jumped"]),
                "passed": sum(v or 0 for v in sim.orders["priority_passed"]),
                "dust_skips": strategy.dust,
                "submitted": sim.orders.height,
                "terminal_states": Counter(sim.orders["status"]),
                "paid_without_jump": placement > 0
                and not any(sim.orders["priority_jumped"]),
                "deadline_markout": sign * (filled * final - gross),
            }
        )
    baseline = rows[3]
    for row in rows:
        benefit = baseline["shortfall"] - row["shortfall"]
        row["benefit_vs_passive_per_million"] = benefit * 1e6 / (initial * size)
        row["extra_size"] = row["filled"] - baseline["filled"]
        # The rate at which the fee eats the gain before fees, holding this
        # run's fills fixed. Same fills as the unpaid arm give exactly 0.
        gain = baseline["shortfall"] - row["shortfall_before_placement"]
        row["conditional_break_even_bps"] = (
            gain * row["rate_bps"] / row["placement"] if row["placement"] else None
        )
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
        "slices": slices,
        "maker_bps": maker_bps,
        "taker_bps": taker_bps,
        "impact": bool(impact),
        "rows": rows,
    }


def paired(replay, windows, *, contrasts=False, **options):
    """Repeat the same arms on matched decision/deadline pairs.

    With contrasts=True, report IOC minus alternative shortfall in basis
    points per window. Positive favors the alternative. Quantiles use nearest
    rank. These descriptive summaries allow overlapping windows.
    """
    from math import ceil

    if not isinstance(contrasts, bool):
        raise ValueError("contrasts must be a boolean")
    # Every decision must use the same arms, including duplicate rates.
    # Otherwise zip below drops paid arms after a one-shot iterable runs out.
    if "priority_bps" in options and options["priority_bps"] is not None:
        options["priority_bps"] = tuple(options["priority_bps"])
    # The replay is immutable across arms and windows. Keep the frame
    # local to this comparison and avoid decoding it for an empty input.
    from functools import cache

    @cache
    def book():
        return replay.top_of_book()

    runs = [_compare(replay, book, start=a, deadline=b, **options) for a, b in windows]
    if not runs:
        raise ValueError("no windows")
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
    result = {"runs": runs, "summary": summary}
    if contrasts:
        from ._contrasts import summarize_contrasts

        result["contrasts"] = summarize_contrasts(runs)
    return result
