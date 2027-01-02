"""Local-only entry points. All monetary arithmetic lives in Rust."""

from __future__ import annotations

import json
from pathlib import Path

from . import _hyperghost as native


def _amount_text(value):
    text = str(value)
    if type(value) is float and "e" in text:
        # Expand the shortest round-trip decimal without rounding it onto
        # the grid. Explicit strings keep the native plain-decimal grammar.
        from decimal import Decimal

        return format(Decimal(text), "f")
    return text


def request(
    side, *, size=None, quote_budget=None, limit=None, limit_bps=None, fee_bps=0
):
    amounts = {"size": size, "quote_budget": quote_budget, "limit": limit}
    return json.dumps(
        dict(
            side=side,
            limit_bps=limit_bps,
            fee_bps=fee_bps,
            **{k: _amount_text(x) for k, x in amounts.items() if x is not None},
        ),
        allow_nan=False,
    )


def cost(side: str, *, book=None, demo=False, **kwargs) -> dict:
    """Walk a depth dict with decimal strings, or explicitly select the synthetic demo."""
    if (book is None) != bool(demo):
        raise ValueError("give a book or demo=True")
    data = None if demo else json.dumps(book, allow_nan=False)
    return json.loads(native.cost_json(data, request(side, **kwargs)))


def _read(value):
    if isinstance(value, list):
        return json.dumps(value, allow_nan=False)
    return Path(value).read_text(encoding="utf-8")


def _exchange_ns(value):
    if value is None or value == "":
        return None
    if isinstance(value, str) and value.isascii() and value.isdecimal():
        value = int(value)
    if type(value) is not int or value < 0:
        raise ValueError("fill time must be a nonnegative integer in milliseconds")
    return value * 1_000_000


def review(
    fills, *, intent=None, replay=None, horizon_ms=1000, tolerance_ms=500
) -> dict:
    """Review one account locally. Inputs are paths or lists of dicts."""
    raw = _read(fills)
    report = json.loads(
        native.review_json(raw, None if intent is None else _read(intent), replay is not None)
    )
    if replay is None:
        return report
    report, records = report
    from bisect import bisect_left
    from decimal import Context, Decimal, localcontext
    from functools import lru_cache

    from .research import _duration_ns

    horizon_ns = _duration_ns(horizon_ms, "horizon")
    tolerance_ns = _duration_ns(tolerance_ms, "tolerance")
    if not horizon_ns:
        raise ValueError("invalid clock constraints")
    b = replay.top_of_book()
    times = b["ts_ns"]
    # For a few fills on a long tape, bisect the Series directly rather
    # than boxing every timestamp. Dense searches benefit from a list.
    if len(times) <= 2048 * len(records):
        times = times.to_list()

    bids, asks = b["bid_px_0"], b["ask_px_0"]

    # One order may have many legs in the same block. Reuse their
    # midpoints, while testing each leg's tolerance independently.
    @lru_cache(maxsize=16)
    def midpoint(i):
        bid, ask = bids[i], asks[i]
        if not (bid and ask and ask > bid):
            return None
        # Retain the decimal midpoint through subtraction. A float average
        # can give opposite nonzero spreads to fills exactly at the mid.
        return (Decimal(str(bid)) + Decimal(str(ask))) / 2

    def mark(i, target):
        if not 0 <= i < len(times) or abs(times[i] - target) > tolerance_ns:
            return None
        return midpoint(i)

    # Native fill prices have at most 12 decimal places and magnitude
    # 10**12. Leave room for both tape prices and the basis point ratio.
    with localcontext(Context(prec=60)):
        for group in report["groups"]:
            if group["market"] != replay._coin:
                raise ValueError("market mismatch")
            sign = 1 if group["side"] == "buy" else -1
            group["marks"] = []
            for index in group["rows"]:
                fill = records[index - 1]
                px = Decimal(fill["px"])
                t = _exchange_ns(fill["time"])
                before = after = None
                # A userFills millisecond can contain the first block even if it
                # starts before that block. Keep the pre-fill cutoff strictly at t.
                if t is not None and len(times) and t + 1_000_000 > times[0] and t <= times[-1]:
                    before = mark(bisect_left(times, t) - 1, t)
                    target = t + horizon_ns
                    after = mark(bisect_left(times, target), target)
                group["marks"].append(
                    {
                        "row": index,
                        "pre_mid": float(before) if before else None,
                        "future_mid": float(after) if after else None,
                        "effective_spread_bps": float(20000 * sign * (px - before) / before)
                        if before
                        else None,
                        "markout_bps": float(10000 * sign * (after - px) / px)
                        if after
                        else None,
                    }
                )
    report["clock"] = {
        "source": "exchange_ms",
        "horizon_ms": horizon_ms,
        "tolerance_ms": tolerance_ms,
    }
    return report


def benchmark(kind="csv", *, directory=None):
    """Return embedded csv, inputs or html text, or a verify or uncertainty dictionary."""
    result = native.benchmark_data(kind, directory)
    return json.loads(result) if kind in ("verify", "uncertainty") else result
