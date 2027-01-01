"""Single-market diagnostics. Timestamps are source times, never receipt times."""

from __future__ import annotations

import json
from bisect import bisect_right
from collections import Counter
from decimal import MAX_PREC, Context, Decimal
from fractions import Fraction
from functools import reduce
from itertools import groupby
from math import isfinite
from operator import index
from pathlib import Path

import polars as pl

from . import _Replay
from .execution import request

_REPLAY_COST = _Replay.cost


def _flag(value):
    return isinstance(value, bool) or getattr(getattr(value, "dtype", None), "kind", None) == "b"


def _finite(value):
    try:
        return not _flag(value) and isfinite(value)
    except (TypeError, ValueError, OverflowError):
        return False


def _cohort(initial, events, start, end):
    # Compare depth in exact decimal units. A 0.15 replacement recovers
    # half of 0.1 + 0.2, regardless of how the initial depth was split.
    exact = Context(prec=MAX_PREC)
    original = {oid: Decimal(str(sz)) for oid, sz in initial.items()}
    live = original.copy()
    departed = Counter()
    recovery = {}
    low = set()
    depth = total = reduce(exact.add, original.values(), Decimal(0))
    thresholds = {pct: exact.multiply(total, pct) for pct in (50, 90)}
    for t, batch in groupby(events, key=lambda x: x["ts_ns"]):
        if t > end:
            break
        for e in batch:
            oid = e["oid"]
            new = Decimal(str(e["size_after"])) if e["size_after"] else 0
            if e["kind"] == "add":
                original.pop(oid, None)
            before = original.get(oid, 0)
            left = min(before, new)
            if before > left:
                reason = e["remove_reason"] or e["kind"]
                departed[reason] = exact.add(departed[reason], exact.subtract(before, left))
                original[oid] = left
            depth = exact.add(depth, exact.subtract(new, live.pop(oid, 0)))
            if new:
                live[oid] = new
        scaled = exact.multiply(depth, 100)
        for pct, threshold in thresholds.items():
            if scaled < threshold:
                low.add(pct)
            elif pct in low:
                recovery.setdefault(pct, t - start)
    retained = reduce(exact.add, original.values(), Decimal(0))
    return {
        "initial": float(total),
        "remaining": float(retained),
        "new_depth": float(exact.subtract(depth, retained)),
        "departed": {reason: float(sz) for reason, sz in departed.items()},
        "survival": float(Fraction(retained) / Fraction(total)) if total else None,
        "recovery_ns": {str(p): recovery.get(p) for p in sorted(low)},
    }


def survival(replay, *, time_ns, side, limit, horizon_ms=1000, size=None):
    """Freeze all displayed orders executable within an absolute cap at observation."""
    if (
        side not in ("buy", "sell")
        or not _finite(time_ns)
        or not _finite(limit)
        or limit <= 0
        or not _finite(horizon_ms)
        or horizon_ms <= 0
    ):
        raise ValueError("bad cohort")
    if size is not None:
        # The cost API accepts decimal strings. Keep their original precision.
        amount = float(size) if isinstance(size, str) else size
        if not _finite(amount) or amount <= 0:
            raise ValueError("bad size")
    time_ns = index(time_ns)
    end = time_ns + _duration_ns(horizon_ms, "horizon")
    if end > 2**63 - 1:
        raise ValueError("bad cohort horizon")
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
    from . import _sent_integer

    # A floating literal can promote the ID column, matching a neighbor
    # above 2**53. Use the sent log's integer rules before both lookups.
    oid = _sent_integer(oid, "oid")
    if cancel_ns is not None:
        if _flag(cancel_ns):
            raise ValueError("bad cancellation time")
        try:
            cancel_ns = index(cancel_ns)
        except TypeError as exc:
            raise ValueError("cancellation time must be integer nanoseconds") from exc
    events = replay.events()
    rows = events.filter(pl.col("oid") == oid).to_dicts()
    if not rows:
        return {"market": replay._coin, "matched": False}
    # A trace can begin with a checkpoint order, without an add on tape.
    if any(r["kind"] == "add" for r in rows[1:]):
        raise ValueError("ambiguous order generation")
    first = rows[0]
    qty = 0
    if first["kind"] != "add":
        prior = replay.book_at(time_ns=first["ts_ns"] - 1)
        live = dict(zip(prior["oid"], prior["sz"]))
        qty = live.get(oid, 0)
    filled = 0
    for e in rows:
        after = e["size_after"] or 0
        if e["kind"] == "fill" or e["remove_reason"] == "fill":
            # A valid partial fill such as 90.95 down to 45.9 must
            # remain on the displayed size grid after subtraction.
            if isinstance(qty, float) or isinstance(after, float):
                executed = Fraction(str(qty)) - Fraction(str(after))
                e["executed"] = float(executed)
            else:
                executed = e["executed"] = qty - after
            filled += executed
            # A remove after a full fill is only book cleanup. A
            # terminal remove with residual size is itself a print.
            if cancel_ns is not None and (e["kind"] == "fill" or qty):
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
    # The last event of each timestamp tells us whether the order
    # survives. Only surviving orders need a queue snapshot.
    stamp = ahead = None
    for e in reversed(rows):
        if stamp != e["ts_ns"]:
            stamp, ahead = e["ts_ns"], None
            if e["size_after"]:
                q = replay.book_at(time_ns=stamp).filter(pl.col("oid") == oid)
                ahead = q["size_ahead"][0] if len(q) else None
        e["ahead_end_of_timestamp"] = ahead
    return {
        "market": replay._coin,
        "matched": True,
        "events": rows,
        "filled": float(filled) if isinstance(filled, Fraction) else filled,
        "remaining": qty,
        "cancel_effective_ns": next(
            (x["ts_ns"] for x in rows if x["remove_reason"] == "cancel"), None
        ),
        "causal_claim": None,
    }


def _duration_ns(ms, name):
    """Convert before Polars arithmetic so large durations cannot wrap."""
    if not _finite(ms) or ms < 0:
        raise ValueError(f"bad {name}")
    try:
        ms = index(ms)  # Expand fixed-width integer scalars before scaling.
    except TypeError:
        # Scale the supplied decimal duration exactly. For example, the
        # binary float product for 0.000123 ms is just over 123 ns.
        if ms == 0:
            return 0
        if not 1e-6 <= float(ms) <= 2**63:
            raise ValueError(f"bad {name}")
        ms = Fraction(str(ms))
    ns = ms * 1_000_000
    if not _finite(ns) or ns > 2**63 - 1 or ns != int(ns):
        raise ValueError(f"bad {name}")
    return int(ns)


def _signed_flow(replay, ev):
    """Net displayed sizes before converting to float, including terminal fills."""
    traded = (pl.col("kind") == "fill") | (pl.col("remove_reason") == "fill")
    ids = ev.filter(traded).select("oid")
    if not len(ids):
        return {}
    # Keep the full history for these IDs, including adds on reuse. Restore
    # tape order before looking up the size just before a terminal removal.
    seed = replay.book_at(time_ns=ev["ts_ns"][0] - 1).select(
        "oid", pl.col("sz").alias("seed")
    )
    trades = (
        ev.with_row_index("_row")
        .join(ids, on="oid", how="semi")
        .sort("_row")
        .with_columns(pl.col("size_after").shift().over("oid").alias("prior"))
        .filter(traded)
        .join(seed, on="oid", how="left")
        .select(
            "ts_ns", "side",
            pl.when(pl.col("kind") == "fill").then(pl.col("size_before"))
            .otherwise(pl.coalesce("prior", "seed")).alias("before"),
            pl.when(pl.col("kind") == "fill").then(pl.col("size_after"))
            .otherwise(0).alias("after"),
        )
    )
    exact = Context(prec=MAX_PREC)
    signed = {}
    for ts, side, before, after in trades.iter_rows():
        if before is None or after is None:
            continue
        size = exact.subtract(Decimal(str(before)), Decimal(str(after)))
        combine = exact.add if side == "ask" else exact.subtract
        signed[ts] = combine(signed.get(ts, 0), size)
    return signed


def tables(replay, *, horizon_ms=1000, tolerance_ms=500, output=None):
    """Separate observable features from forward labels. A late or missing mark is null."""
    horizon_ns = _duration_ns(horizon_ms, "horizon")
    tolerance_ns = _duration_ns(tolerance_ms, "tolerance")
    if not horizon_ns:
        raise ValueError("bad horizon")
    b = replay.top_of_book()
    ev = replay.events()
    if not len(b) or b["ts_ns"].n_unique() != len(b):
        raise ValueError("need unique block times")
    if b["ts_ns"].max() > 2**63 - 1 - horizon_ns:
        raise ValueError("horizon exceeds signed nanosecond timestamp range")
    flow = ev.group_by("ts_ns").agg(
        pl.col("seq").max().alias("last_seq"),
        pl.col("height").max(),
    )
    signed = _signed_flow(replay, ev)
    flow = flow.with_columns(
        pl.Series("signed_taker_size", [float(signed.get(t, 0)) for t in flow["ts_ns"]],
                  dtype=pl.Float64)
    )
    bid, ask = pl.col("bid_px_0"), pl.col("ask_px_0")
    x, y = pl.col("bid_sz_0"), pl.col("ask_sz_0")
    f = b.join(flow, on="ts_ns").sort("block")
    # Keep twice the midpoint in displayed decimal units until after
    # subtraction. Equal mids can come from different bid/ask pairs.
    exact = Context(prec=MAX_PREC)
    ratio = Context(prec=40)
    half = Decimal("0.5")
    totals = {}
    mids = []
    for ts, left, right in f.select("ts_ns", bid, ask).iter_rows():
        if left is None or right is None or right <= left:
            mids.append(None)
            continue
        total = exact.add(Decimal(str(left)), Decimal(str(right)))
        totals[ts] = total
        mids.append(float(exact.multiply(total, half)))

    def feature(name, a, b, expression):
        # Integer adapters can wrap on subtraction, addition or scaling.
        # Preserve one-lot and one-tick differences above float precision.
        if not (f[a].dtype.is_integer() and f[b].dtype.is_integer()):
            return expression.alias(name)
        spread = name == "spread_bps"
        scale = 20_000 if spread else 1
        values = [
            None if left is None or right is None or left + right <= 0 or (spread and left <= right)
            else (left - right) * scale / (left + right)
            for left, right in zip(f[a], f[b])
        ]
        return pl.Series(name, values, dtype=pl.Float64)

    f = f.with_columns(
        pl.lit(replay._coin).alias("market"),
        pl.Series("mid", mids, dtype=pl.Float64),
        feature("imbalance", "bid_sz_0", "ask_sz_0", pl.when(x + y > 0).then((x - y) / (x + y))),
        pl.col("ts_ns").cast(pl.Int64),
    )
    f = f.with_columns(feature("spread_bps", "ask_px_0", "bid_px_0", (ask - bid) * 10000 / pl.col("mid")))
    labels = (
        f.select(
            "market",
            "block",
            "ts_ns",
            "mid",
            (pl.col("ts_ns") + horizon_ns).alias("target_ns"),
        )
        .join_asof(
            f.select(
                pl.col("ts_ns").alias("mark_ns"), pl.col("mid").alias("future_mid")
            ),
            left_on="target_ns",
            right_on="mark_ns",
            strategy="forward",
            tolerance=tolerance_ns,
        )
    )
    returns = []
    for ts, mark in labels.select("ts_ns", "mark_ns").iter_rows():
        if ts not in totals or mark not in totals:
            returns.append(None)
            continue
        change = exact.subtract(totals[mark], totals[ts])
        returns.append(float(ratio.divide(exact.multiply(change, 10000), totals[ts])))
    labels = labels.with_columns(pl.Series("return_bps", returns, dtype=pl.Float64))
    if output:
        path = Path(output)
        path.mkdir(parents=True, exist_ok=False)
        f.write_parquet(path / "features.parquet")
        labels.write_parquet(path / "labels.parquet")
    return f, labels


def _price_units(value):
    # Preserve precise inputs. Numeric adapters may customize their display,
    # so use a decimal representation only when it agrees with the number.
    numeric = float(value)
    try:
        units = Fraction(str(value))
        if float(units) == numeric:
            return units
    except (ValueError, OverflowError, ZeroDivisionError):
        pass
    return Fraction(str(numeric))


def _reference_basis(ref, age, max_age_ns, multiplier, mid):
    if not ref:
        return "absent", None
    if ref.get("closed"):
        return "closed", None
    if age > max_age_ns:
        return "stale", None
    px = ref.get("px")
    if not _finite(px) or px <= 0:
        return "invalid", None
    scaled = float(px) * float(multiplier)
    if not isfinite(scaled) or scaled <= 0:
        return "invalid", None
    # A missing or unusable local mid does not change reference quality.
    try:
        local = float(mid)
    except (TypeError, ValueError, OverflowError):
        return "valid", None
    if not isfinite(local) or local <= 0:
        return "valid", None
    # Price strings can carry a half tick that disappears in float.
    # Scale and subtract in the supplied units before rounding the ratio.
    try:
        reference = _price_units(px) * _price_units(multiplier)
        basis = float(10_000 * (_price_units(mid) - reference) / reference)
    except OverflowError:
        return "invalid", None
    if not isfinite(basis):
        return "invalid", None
    return "valid", basis


def _sample_costs(replay, times, budget):
    # The fixed clock is nondecreasing and starts at an observed event.
    # Keep custom replay adapters and overridden cost methods in control.
    if (
        len(times) < 2
        or getattr(replay.cost, "__func__", None) is not _REPLAY_COST
        or not callable(getattr(replay._session, "cost_times_json", None))
    ):
        for t in times:
            yield replay.cost("buy", time_ns=t, quote_budget=budget)
        return
    options = request("buy", quote_budget=budget)
    for cost in json.loads(replay._session.cost_times_json(options, times)):
        cost["market"] = replay._coin
        yield cost


def quality(replay, *, budget, reference=(), max_age_ms=1000, multiplier=1, samples=10):
    """Time-weighted BBO and fixed-clock buy capacity. Reference prices in quote per unit."""
    if _flag(samples):
        raise ValueError("samples must be a positive integer")
    try:
        samples = index(samples)
    except TypeError as exc:
        raise ValueError("samples must be a positive integer") from exc
    if samples < 1 or not all(
        _finite(v) and v > 0 for v in (budget, multiplier, max_age_ms)
    ):
        raise ValueError("bad quality options")
    max_age_ns = _duration_ns(max_age_ms, "reference age")
    # Hold each price alongside its integer clock so as-of lookups cannot
    # round a later quote down to the observation time at epoch scale.
    quotes = []
    ref_times = []
    for r in reference:
        t = r["ts_ns"]
        if not _finite(t):
            raise ValueError("reference times must be integer nanoseconds")
        try:
            t = index(t)
        except TypeError as exc:
            raise ValueError("reference times must be integer nanoseconds") from exc
        if ref_times and t <= ref_times[-1]:
            raise ValueError("reference times must be strictly ordered")
        ref_times.append(t)
        # A streaming adapter may reuse one mapping for every row.
        quotes.append({"px": r.get("px"), "closed": r.get("closed")})
    def price(value):
        # Expand integer ticks before comparison and weighted arithmetic.
        # Fixed-width floats can also overflow while weighting the spread.
        dtype = getattr(value, "dtype", None)
        kind = getattr(dtype, "kind", None)
        # Reject flags before __index__ can turn them into unit prices.
        if isinstance(value, bool) or kind == "b":
            return None
        if kind == "f" and dtype.itemsize <= 8:
            return float(value)
        return index(value) if hasattr(value, "__index__") else value

    def prices(column):
        return map(price, column) if column.dtype in (pl.Object, pl.Boolean) else column

    top = replay.top_of_book()
    if isinstance(top, pl.DataFrame):
        if top.height < 2:
            raise ValueError("insufficient history")
        ticks = top["ts_ns"]
        first, last = ticks[0], ticks[-1]
        intervals = zip(ticks, ticks.slice(1), prices(top["bid_px_0"]), prices(top["ask_px_0"]))
    else:
        # Adapters can carry metadata that has no Polars representation.
        rows = top.to_dicts()
        if len(rows) < 2:
            raise ValueError("insufficient history")
        first, last = rows[0]["ts_ns"], rows[-1]["ts_ns"]
        intervals = ((a["ts_ns"], b["ts_ns"], price(a["bid_px_0"]), price(a["ask_px_0"]))
                     for a, b in zip(rows, rows[1:]))  # noqa: RUF007 - Python 3.9
    # Row adapters and object columns can carry fixed-width clocks.
    # Mixed signedness may promote subtraction to float at epoch scale.
    first, last = index(first), index(last)
    durations = Counter()
    spread = 0
    infinity = float("inf")
    for t, u, x, y in intervals:
        dt = index(u) - index(t)
        if dt < 0:
            raise ValueError("book timestamps must be nondecreasing")
        # Bound both sides without narrowing integer ticks to floats.
        if x and y and 0 < x < y and y != infinity:
            used = min(dt, max_age_ns)
            # A float can erase an adjacent integer tick at 2**53 or
            # overflow during scaling even when the ratio is bounded.
            if y >= 2**53 and (isinstance(x, float) or isinstance(y, float)):
                left, right = Fraction(x), Fraction(y)
                spread += float(used * 20000 * (right - left) / (left + right))
            else:
                spread += used * 20000 * (y - x) / (x + y)
            durations["valid"] += used
            durations["stale"] += dt - used
        else:
            durations["invalid"] += dt
    observations = []
    times = [first + (last - first) * i // samples for i in range(samples)]
    for t, cost in zip(times, _sample_costs(replay, times, budget)):
        j = bisect_right(ref_times, t) - 1
        r = quotes[j] if j >= 0 else None
        age = t - ref_times[j] if r else None
        status, basis = _reference_basis(r, age, max_age_ns, multiplier, cost["mid"])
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
