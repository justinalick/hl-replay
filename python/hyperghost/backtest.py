"""Is a backtest's profit real, and does it survive a slower connection?

::

    from hyperghost import backtest, kit
    import hyperghost

    r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
    sim = r.simulate(kit.JoinTouch(size=0.3), latency=2, maker_fee=0.00015)
    backtest.interval(r, sim)              # net PnL with a 95% interval and a verdict

    backtest.break_even("latency.json")    # the slowest delay that still makes money
    backtest.walk_forward("walk.json")     # tune, test on what follows, move on, repeat

:func:`break_even` and :func:`walk_forward` start worker processes with
``spawn``: in a script, call them under ``if __name__ == "__main__":``, or
pass ``workers=1``.

:func:`funding` charges the hourly funding payments that
``Simulation.pnl`` leaves out, and the three functions above take the same
rates. Everything rests on ``simulate``, so the limits of its fills
(docs/limits.md) apply to every number here, and no interval covers them.
See docs/backtest.md.
"""

from __future__ import annotations

from copy import deepcopy
import hashlib
import json
import math
import os
import random
from bisect import bisect_left
from datetime import date, timedelta
from decimal import MAX_PREC, Context, Decimal
from operator import mul
from pathlib import Path
from statistics import NormalDist, mean, stdev

import hyperghost

from . import _hours, _july2026, kit

__all__ = ["interval", "funding", "break_even", "walk_forward", "split_archive"]

_HOUR_NS = 3_600 * 10**9
_MIN_BUCKETS = 10
_MIN_DAYS = 5
# Hyperliquid caps funding at 0.5% an hour (it was 4%): a larger number is a
# rate in percent or in basis points, not a fraction.
_MAX_RATE = 0.05


# --- the PnL of one run over time -----------------------------------------

def _marks(replay, last=None):
    """Block times and mids, one per block that touches the coin."""
    return kit._project_marks(replay, last, True)


def _simulation_marks(replay, sim):
    """Reject a different market or window before using fill block indices."""
    recorded = getattr(sim, "assumptions", {})
    if recorded.get("market", replay._coin) != replay._coin:
        raise ValueError("simulation market differs from the replay market")
    window = recorded.get("window")
    if window is not None and hasattr(replay, "_first_last"):
        fields = ("first_height", "first_ts_ns", "last_height", "last_ts_ns")
        if any(window[k] != v for k, v in zip(fields, replay._first_last())):
            raise ValueError("simulation window differs from the replay window")
    ts, mids = _marks(replay)
    if window is not None and window["blocks"] != len(ts):
        raise ValueError("simulation window has a different number of blocks")
    return ts, mids


def _net(sim):
    """The net PnL of a run. Raises when the simulator could not value it."""
    net = sim.pnl["net"]
    if net is None:
        raise ValueError("a position is open at the end and the book has no mid to value it at")
    return float(net)


def _fees_by_block(sim):
    """What each block cost in fees. Trading fees fall on their fill. The two
    priority totals are spread over the orders that can have paid them, by
    notional: exact in total, approximate in time."""
    f, pnl, o = sim.fills, sim.pnl, sim.assumptions["options"]
    out = {}

    def add(block, fee):
        out[block] = out.get(block, 0.0) + fee

    for b, px, sz, liq in zip(f["block"], f["px"], f["sz"], f["liquidity"]):
        add(b, px * sz * (o["maker_fee"] if liq == "maker" else o["taker_fee"]))

    def spread(total, shares):
        whole = sum(w for _, w in shares)
        if total and not whole:
            raise ValueError("priority fees were charged but no order can have paid them")
        for b, w in shares:
            add(b, total * w / whole if whole else 0.0)

    if pnl["alo_priority_fees"]:
        d = sim.orders
        # Only a fresh post-only order pays: the replacement a modify places does not.
        spread(pnl["alo_priority_fees"],
               [(b, px * sz) for b, px, sz, tif, st, old in zip(d["live_block"], d["px"], d["sz"], d["tif"],
                                                                 d["status"], d["replaces"])
                if tif == "alo" and old is None and st not in ("pending", "rejected", "not_modified")])
    if pnl["taker_priority_fees"]:
        tif = dict(zip(sim.orders["order_id"], sim.orders["tif"]))
        spread(pnl["taker_priority_fees"],
               [(b, px * sz) for i, b, px, sz, liq in zip(f["order_id"], f["block"], f["px"], f["sz"], f["liquidity"])
                if liq == "taker" and tif[i] == "ioc"])
    return out


def _rates(rates, market):
    """Funding rates as sorted (time_ns, rate), from the rows of the public
    ``fundingHistory`` request or a JSON file of them."""
    if isinstance(rates, (str, os.PathLike)):
        rates = json.loads(Path(rates).read_text())
    by_hour = {}
    for r in rates:
        if "coin" in r and r["coin"] != market:
            raise ValueError(f"funding rates are for {r['coin']!r}, the replay is {market!r}")
        ms = r["time"]
        if isinstance(ms, str) and ms.isascii() and ms.isdecimal():
            ms = int(ms)
        if type(ms) is not int or not 0 <= ms <= (2**64 - 1) // 1_000_000:
            raise ValueError("funding time must be a nonnegative integer in milliseconds within the replay clock")
        if isinstance(r["fundingRate"], bool):
            raise ValueError("funding rate must be a fraction, not a boolean")
        t, rate = ms * 1_000_000, float(r["fundingRate"])
        if not abs(rate) <= _MAX_RATE:
            raise ValueError(f"funding rate {rate} at {r['time']}: give the fraction paid per hour "
                             "(0.0000125 is 0.00125%), as fundingHistory does")
        if by_hour.setdefault(t // _HOUR_NS, (t, rate)) != (t, rate):
            raise ValueError(f"two funding rates for the hour of {hyperghost._utc(t)}")
    return by_hour


def _fill_positions(sim):
    """Block, signed size and position after each fill."""
    # Fills expose decimal lots as floats. Sum their decimal values so a
    # round trip ends flat even when its legs are large or split many ways.
    exact, pos = Context(prec=MAX_PREC), Decimal(0)
    decimals, large = getattr(sim, "_large_fills", None) or (0, ())
    counts = iter(large)
    next_large = next(counts, None)
    fills = zip(sim.fills["block"], sim.fills["side"], sim.fills["sz"])
    for i, (b, side, sz) in enumerate(fills):
        q = sz if side == "bid" else -sz
        if next_large is not None and i == next_large[0]:
            # A large fill can lose a lot when converted to a display
            # float. Retain the simulator's float for the cash leg.
            lots = next_large[1] if side == "bid" else -next_large[1]
            delta = Decimal(f"{lots}e-{decimals}")
            next_large = next(counts, None)
        else:
            delta = Decimal(str(q))
        pos = exact.add(pos, delta)
        yield b, q, float(pos)


def _funding(ts, mids, sim, rates, market):
    """Funding payments of one run, or, without rates, the hours it held a
    position into: (payments, hours)."""
    table = None if rates is None else _rates(rates, market)
    paid, hours = [], []
    if not ts:
        return paid, hours
    # Both fills and payments arrive in time order. Keep one lookahead
    # instead of saving a timestamp and position for every fill.
    fills = _fill_positions(sim)
    upcoming = None
    pos = 0.0
    for h in range(ts[0] // _HOUR_NS, ts[-1] // _HOUR_NS + 1):
        row = None if table is None else table.get(h)
        t = h * _HOUR_NS if row is None else row[0]
        if not ts[0] < t <= ts[-1]:
            continue
        if upcoming is None:
            upcoming = next(fills, None)
        while upcoming is not None and ts[upcoming[0]] < t:
            pos = upcoming[2]
            upcoming = next(fills, None)
        if not pos:
            continue
        hours.append(t)
        if table is None:
            continue
        if row is None:
            raise ValueError(f"no funding rate for {hyperghost._utc(t)}, when the run held {pos:g} {market}: "
                             "give a rate for every hour of the window")
        px = mids[bisect_left(ts, t) - 1]
        if px is None:
            raise ValueError(f"no mid before the funding payment at {hyperghost._utc(t)}")
        paid.append({"ts_ns": t, "position": pos, "px": px, "rate": row[1], "pnl": -pos * px * row[1]})
    return paid, hours


def funding(replay, sim, rates) -> dict:
    """The hourly funding payments a simulated position would have made or
    received, which ``sim.pnl`` does not include.

    ``rates`` are the rows Hyperliquid's public ``fundingHistory`` request
    returns (``{"coin", "fundingRate", "time"}``, time in milliseconds), or
    the path of a JSON file of them. Every hour is paid on the position held
    just before the payment: position * price * rate, from longs to shorts
    when the rate is positive.

    Returns ``pnl`` (negative when the run paid), ``net`` (``sim.pnl["net"]``
    plus that) and ``payments``. An hour that found a position open and has
    no rate raises.

    The exchange uses the oracle price, which node data does not hold. This
    uses the last mid before the payment, so each payment is off by the
    perp's premium over the oracle, in proportion. The strategy does not see
    the payments while it runs.
    """
    ts, mids = _simulation_marks(replay, sim)
    paid, _ = _funding(ts, mids, sim, rates, replay._coin)
    total = sum(p["pnl"] for p in paid)
    return {"market": replay._coin, "pnl": total, "net": _net(sim) + total, "payments": paid}


def _buckets(ts, mids, sim, payments, bucket_ns):
    """Net PnL earned in each ``bucket_ns`` of UTC time, marked at the mid:
    {bucket number: PnL}, quiet buckets included."""
    if not ts:
        return {}
    flow = {}  # block -> (position, cash) after the last fill
    balance = 0.0
    for (b, q, position), px in zip(_fill_positions(sim), sim.fills["px"]):
        balance -= q * px
        flow[b] = position, balance
    # Like the simulator, value gross inventory before deducting fees.
    # Combining fees with a large offsetting cash balance can erase them.
    fees = _fees_by_block(sim)
    out = {k: 0.0 for k in range(ts[0] // bucket_ns, ts[-1] // bucket_ns + 1)}
    pos = cash = charged = before = value = 0.0
    key = ts[0] // bucket_ns
    for i, t in enumerate(ts):
        k = t // bucket_ns
        if k != key:
            out[key] += value - before
            before, key = value, k
        if i in flow:
            pos, cash = flow[i]
        charged += fees.get(i, 0.0)
        if pos and mids[i] is None:
            raise ValueError(f"no mid at block {i}: cannot mark the position")
        value = cash + (pos * mids[i] if pos else 0.0) - charged
    out[key] += value - before
    # The path is rebuilt here from the fills: it must end where the simulator did.
    net = _net(sim)
    if not math.isclose(value, net, abs_tol=1e-6 * max(1.0, abs(cash))):
        raise ValueError(f"the PnL path ends at {value}, the simulation at {net}: cannot split it over time")
    for p in payments:
        out[p["ts_ns"] // bucket_ns] += p["pnl"]
    return out


# --- is it distinguishable from luck? -------------------------------------

def _t975(df):
    """The 97.5% quantile of Student's t, by its expansion around the normal
    (Abramowitz and Stegun 26.7.5): within 0.001 from 4 degrees up."""
    z = NormalDist().inv_cdf(0.975)
    return (z + (z**3 + z) / (4 * df) + (5 * z**5 + 16 * z**3 + 3 * z) / (96 * df**2)
            + (3 * z**7 + 19 * z**5 + 17 * z**3 - 15 * z) / (384 * df**3)
            + (79 * z**9 + 776 * z**7 + 1482 * z**5 - 1920 * z**3 - 945 * z) / (92160 * df**4))


def _lag1(b):
    """Correlation of each bucket's PnL with the next one's."""
    m = mean(b.values())
    var = sum((x - m) ** 2 for x in b.values())
    return sum((x - m) * (b[k + 1] - m) for k, x in b.items() if k + 1 in b) / var if var else 0.0


def _merge(b, times, *, total=math.fsum):
    # Each width starts again from the original observations.
    groups = {}
    for k, x in b.items():
        groups.setdefault(k // times, []).append(x)
    return {k: total(values) for k, values in groups.items()}


def _days(buckets, bucket_s, *, total=math.fsum):
    """PnL per UTC day that counts as one, for the interval over days, and
    how many days with data do not count.

    That interval takes the days as observations of one kind, so a day
    counts when it has more than half as many buckets as the day with the
    most. Short sessions of one length all count. A first block stamped a
    moment before midnight, or a recording that runs an hour into the next
    day, is no day of its own: its PnL goes with the nearest day that
    counts, the earlier of two. The rule sees buckets, not the time inside
    one: with a bucket of a whole day, every day that has one counts."""
    per = 86_400 // bucket_s
    size = {}
    for k in buckets:
        size[k // per] = size.get(k // per, 0) + 1
    most = max(size.values(), default=0)
    counted = sorted(d for d, n in size.items() if 2 * n > most)
    # Only the two neighbors of a short day can be closest. Counted
    # days are sorted, so min() keeps the earlier one in a tie.
    home = {}
    for d, n in size.items():
        if 2 * n > most:
            home[d] = d
        else:
            i = bisect_left(counted, d)
            home[d] = min(counted[max(0, i - 1):i + 1], key=lambda c: abs(c - d))
    # Compensate within each reported day. The bootstrap instead
    # accumulates in exact integer units while grouping.
    groups = {d: [] for d in counted}
    for k, x in buckets.items():
        groups[home[k // per]].append(x)
    return {d: total(values) for d, values in groups.items()}, len(size) - len(counted)


def _judge(buckets, bucket_s, *, traded=False):
    """Net, a 95% interval and a verdict from PnL per time bucket."""
    b, size = buckets, bucket_s
    # Neighboring buckets that move together make the interval too narrow:
    # use longer ones until they do not, while enough are left.
    correlated = False
    while len(b) > 2:
        correlated = _lag1(b) > 2 / math.sqrt(len(b))
        if not correlated:
            break
        wider = _merge(buckets, 2 * size // bucket_s)
        if len(wider) < _MIN_BUCKETS:
            break
        b, size = wider, 2 * size
    active = sum(x != 0 for x in b.values())
    by_day, short = _days(buckets, bucket_s)
    days = len(by_day)
    net = math.fsum(buckets.values())
    out = {"net": net, "low": None, "high": None, "bucket_s": size, "buckets": len(b), "active_buckets": active,
           "days": days, "short_days": short, "day_low": None, "day_high": None,
           # Not `datetime.fromtimestamp`: on Windows it takes no time before 1970 or after the year 3000.
           "by_day": [{"day": (date(1970, 1, 1) + timedelta(days=d)).isoformat(), "net": x}
                      for d, x in sorted(by_day.items())]}
    if not active:
        if traded:
            out["verdict"] = "too_short"
            out["text"] = "Trades occurred, but no stretch made or lost money."
        else:
            out["verdict"], out["text"] = "no_trades", "Nothing traded, so there is nothing to judge."
        return out
    if days >= _MIN_DAYS:
        half = _t975(days - 1) * stdev(by_day.values()) * math.sqrt(days)
        out["day_low"], out["day_high"] = net - half, net + half
    if active < _MIN_BUCKETS:
        out["verdict"] = "too_short"
        out["text"] = (f"Only {active} stretches of {size:g} s made or lost money: too few to tell profit "
                       "from luck.")
        return out
    half = _t975(len(b) - 1) * stdev(b.values()) * math.sqrt(len(b))
    out["low"], out["high"] = net - half, net + half
    if correlated:
        out["verdict"] = "too_short"
        out["text"] = ("Neighboring stretches of time still move together at the longest length this window "
                       "allows, so the interval is too narrow to use: run a longer window.")
        return out
    # With days to compare, a result must also stand out from how they differ.
    low = out["low"] if out["day_low"] is None else min(out["low"], out["day_low"])
    high = out["high"] if out["day_high"] is None else max(out["high"], out["day_high"])
    out["verdict"] = "profit" if low > 0 else "loss" if high < 0 else "unclear"
    out["text"] = {
        "profit": "The profit is larger than chance explains within these hours.",
        "loss": "The loss is larger than chance explains within these hours.",
        "unclear": "This result cannot be told apart from luck: the interval includes zero.",
    }[out["verdict"]]
    if days < _MIN_DAYS:
        part = "" if not short else " and part of another" if short == 1 else f" and parts of {short} others"
        out["text"] += (f" The data covers {days} day{'s' if days > 1 else ''}{part}, so the interval says nothing "
                        "about how other days differ.")
    elif out["verdict"] != "unclear":
        out["text"] += f" It is also larger than the differences between the {days} days explain."
    elif out["low"] > 0 or out["high"] < 0:
        out["text"] = (f"This result cannot be told apart from luck. The interval for stretches of {size} s "
                       f"excludes zero, but the interval over {days} days includes zero.")
    return out


def _bucket_s(v):
    if isinstance(v, bool) or not isinstance(v, int) or v < 1 or 86_400 % v:
        raise ValueError("bucket_s must be a whole number of seconds that divides a day")
    return v


def interval(replay, sim, *, bucket_s: int = 60, rates=None) -> dict:
    """The net PnL of a simulation with a 95% interval, and whether it can be
    told apart from luck.

    The run is cut into ``bucket_s`` stretches of time and the PnL of each,
    marked at the mid, is one observation. The interval is Student's t on
    those (the delete-one jackknife of the total). When neighboring
    stretches move together it uses stretches twice as long, and again,
    while at least 10 are left; ``bucket_s`` in the result is the length
    used. Pass funding ``rates`` (see :func:`funding`) to include funding;
    without them ``unpaid_funding_hours`` counts the payments left out.

    ``by_day`` is the net PnL of each UTC day and ``days`` their number.
    From five days up, ``day_low`` and ``day_high`` are a second interval,
    with the days as observations, and the verdict is ``"profit"`` or
    ``"loss"`` only when neither interval includes zero. A day counts when
    it has more than half as many stretches as the day with the most:
    short sessions of one length are days, a first block stamped a moment
    before midnight is not, and its PnL is counted with the nearest day
    that is. ``short_days`` is the number of days with data that do not
    count.

    ``verdict`` is ``"profit"``, ``"loss"``, ``"unclear"`` (an interval
    includes zero), ``"too_short"`` (fewer than 10 stretches made or lost
    money, or they move together at every length the window allows) or
    ``"no_trades"``; ``text`` says it in words. A run with fills and zero
    PnL in every stretch is ``"too_short"``.

    Below five days it measures luck within the hours replayed, not how
    other days differ. It never covers errors in the simulated fills, or a strategy chosen because
    it did well on these same hours: for that use :func:`walk_forward`.
    """
    bucket_s = _bucket_s(bucket_s)
    ts, mids = _simulation_marks(replay, sim)
    paid, hours = _funding(ts, mids, sim, rates, replay._coin)
    out = _judge(_buckets(ts, mids, sim, paid, bucket_s * 10**9), bucket_s, traded=bool(sim.fills.height))
    out["funding"] = sum(p["pnl"] for p in paid) if rates is not None else None
    out["unpaid_funding_hours"] = 0 if rates is not None else len(hours)
    return out


# --- runs from a config ---------------------------------------------------

_CACHE: dict = {}


def _run(job, *, cache=_CACHE):
    """One strategy on one window, in a worker process: a row, and its PnL
    per time bucket under ``_buckets``."""
    key = json.dumps(job["window"], sort_keys=True)
    if key not in cache:
        cache.clear()  # one window per worker at a time
        r = job["replay"] if "replay" in job else kit._load(job["window"])
        if "bounds" in job and not isinstance(r, dict) and (r._coin, *r._session.node_bounds) != job["bounds"]:
            raise ValueError("window bounds changed after preflight")
        cache[key] = (r, None if isinstance(r, dict) else _marks(r))
    r, marks = cache[key]
    strategy = kit._strategy_class(job["strategy"])(**deepcopy(job["params"]))
    if marks is None:  # an archive: stream it, one interval in memory
        ts, mids = [], []

        def windows():
            for w in kit._checked_segments(r, job.get("bounds")):
                t, m = _marks(w, mids[-1] if mids else None)
                ts.extend(t)
                mids.extend(m)
                yield w

        sim = hyperghost.simulate_segments(windows(), strategy, **job["simulate"])
        market = r["coin"]
    else:
        (ts, mids), market = marks, r._coin
        sim = r.simulate(strategy, **job["simulate"])
    return {"window": job["window"].get("label"), "market": market, "params": job["params"],
            **_numbers(ts, mids, sim, job, market)}


def _numbers(ts, mids, sim, job, market):
    rates = job["funding"].get(market)
    paid, hours = _funding(ts, mids, sim, rates, market)
    fund = sum(p["pnl"] for p in paid)
    return {"net": _net(sim) + fund, "fees": float(sim.pnl["fees"]),
            "funding": fund if rates is not None else None,
            "unpaid_funding_hours": 0 if rates is not None else len(hours),
            "fills": sim.fills.height, "position": float(sim.pnl["position"]), "blocks": len(ts),
            "seconds": (ts[-1] - ts[0]) / 1e9 if ts else 0.0,
            "_intervals": max(len(ts) - 1, 0),
            "_buckets": _buckets(ts, mids, sim, paid, job["bucket_s"] * 10**9)}


def _stretch(windows, jobs):
    """Every job over one stretch of July 2026 hours, loaded once."""
    ts, mids = [], []
    start = _hours.start_ns(windows)

    def each():
        for w in windows:
            t, m = _marks(w, mids[-1] if mids else None)
            # The first block of an hour can carry a time just before it. At
            # midnight that would count as one more day.
            ts.extend(start if start - _july2026.EDGE_NS < x < start else x for x in t)
            mids.extend(m)
            yield w

    sims = kit._simulate_together(each(), jobs)
    return [_numbers(ts, mids, sim, job, windows.market) for sim, job in zip(sims, jobs)]


def _row(r):
    return {k: v for k, v in r.items() if k not in ("_buckets", "_intervals")}


def _together(rows):
    """PnL per bucket summed over runs; markets that share a stretch of time
    share its bucket, so their common moves count once."""
    out, shared = {}, {}
    for r in rows:
        for k, x in r["_buckets"].items():
            if k not in out:
                out[k] = x
            else:
                if k not in shared:
                    shared[k] = [out[k]]
                shared[k].append(x)
    # Round once per shared bucket. A small gain between two offsetting
    # returns must not disappear when the market order changes.
    for k, values in shared.items():
        out[k] = math.fsum(values)
    return out


def _prepare(steps, workers):
    # Reuse verified sessions within the same memory budget as a sweep.
    # Workers receive only specifications and the bounds they must verify.
    budget = kit._PREFLIGHT_BYTES if workers == 1 else 0
    prepared = []
    for step in steps:
        group = []
        for spec in step:
            item, budget = kit._prepare(spec, budget)
            group.append(item)
        prepared.append(group)
    return prepared


def _resolved(item, role):
    spec = item["window"]
    if "fixture" in spec or "paths" in spec or "archive" in spec:
        return kit._prepared_report(item, role)
    # File-backed datasets also need their manifest fingerprints.
    return kit._resolved(spec, role)


def _config(config, need, optional, out=None):
    if not isinstance(config, dict):
        config = json.loads(Path(config).read_text())
    cfg = json.loads(json.dumps(config))  # plain JSON, a copy
    if out is not None:
        kit._strict_config(cfg)
    for k in need:
        if k not in cfg:
            raise ValueError(f"the config needs {k!r} (see docs/backtest.md)")
    unknown = sorted(set(cfg) - set(need) - set(optional))
    if unknown:
        raise ValueError(f"unknown config keys {unknown}: use {sorted((*need, *optional))}")
    for k, kind in {"latencies": list, "windows": list, "steps": list, "grid": dict, "params": dict,
                    "simulate": dict, "funding": dict}.items():
        if k in cfg and not isinstance(cfg[k], kind):
            shape = "a list, [...]" if kind is list else "an object, {...}"
            raise ValueError(f"{k!r} must be {shape} (see docs/backtest.md)")
    _bucket_s(cfg.get("bucket_s", 60))
    rates = {}
    for market, rows in cfg.get("funding", {}).items():
        rates[market] = json.loads(Path(rows).read_text()) if isinstance(rows, str) else rows
        _rates(rates[market], market)
    return cfg, rates


def _finish(cfg, rates, windows, caveats, rows, body, out):
    caveats += _hours.caveats(rows)
    caveats += kit._option_caveats(cfg.get("simulate", {}), cfg.get("latencies", ()))
    unpaid = sum(r["unpaid_funding_hours"] for r in rows)
    if unpaid:
        caveats.append(f"Funding is left out: these runs held a position into {unpaid} hourly payments. "
                       "Give 'funding' rates to include them.")
    caveats.append("Fills lean conservative and other traders do not react (docs/limits.md). The intervals "
                   "do not cover either.")
    result = {"schema": 1, "hyperghost_version": hyperghost.__version__, "config": cfg,
              "config_sha256": hashlib.sha256(json.dumps(cfg, sort_keys=True).encode()).hexdigest(),
              "funding_sha256": {m: hashlib.sha256(json.dumps(r, sort_keys=True).encode()).hexdigest()
                                 for m, r in rates.items()},
              "windows": windows, **body, "caveats": caveats}
    if out is not None:
        Path(out).write_text(json.dumps(result, indent=1, allow_nan=False) + "\n")
    return result


def break_even(config, *, workers: int | None = None, out: str | os.PathLike | None = None) -> dict:
    """Run one strategy at a range of delays and find the slowest one at which
    it still makes money.

    ``config`` is a dict or the path of a JSON file::

        {"strategy": "join_touch",            # a kit.BASELINES name or "module:Class"
         "params": {"size": 0.3},
         "latencies": [1, 2, 4, 8, 16],       # in blocks, fastest first
         "simulate": {"maker_fee": 0.00015},  # options of simulate, except latency
         "windows": [{"label": "day 1", "archive": "hl-data/sol-2026-12-16"}],
         "bucket_s": 60,                      # optional, see interval()
         "funding": {"SOL": "sol-funding.json"}}   # optional, see funding()

    Windows are those of :func:`hyperghost.kit.sweep`. Each run starts flat
    with a fresh strategy, and the PnL of a delay is the total over the
    windows.

    - ``rows``: per delay, ``net`` with its interval and verdict (see
      :func:`interval`), ``delay_ms`` (the delay times the average time
      between blocks that touch the coin; None if the delay is not a whole
      number of blocks or there are no observed intervals) and one row per
      window. Delays given as a dict
      (:meth:`hyperghost.Delays.to_dict`) are named here, and in the three
      fields below, by :meth:`hyperghost.Delays.describe`: their samples
      stay in ``config`` alone.
    - ``break_even``: the slowest delay at which net PnL is above zero there
      and at every faster delay tried; None if the fastest already loses.
      ``reached_end`` is True when no delay tried lost money, so the real
      one is slower still.
    - ``clear_to``: the same, counting only delays whose interval is above
      zero. This is the one to rely on.
    - ``profitable_again``: slower delays that make money after a faster one
      did not. A slower order seldom has a real advantage, so any entry here
      says the differences between delays are mostly noise.

    ``out`` writes the result, with ``config`` in it, as strict JSON. A
    config that holds ``inf`` or NaN is then refused before any run.
    """
    cfg, rates = _config(config, ("strategy", "latencies", "windows"),
                         ("params", "simulate", "bucket_s", "funding"), out)
    lat, windows = cfg["latencies"], cfg["windows"]
    if not windows:
        raise ValueError("give at least one window")
    if not lat:
        raise ValueError("give at least one latency")
    if "latency" in cfg.get("simulate", {}):
        raise ValueError("give the delays in 'latencies', not in 'simulate'")
    whole = all(isinstance(x, int) and not isinstance(x, bool) for x in lat)
    if whole and any(b <= a for a, b in zip(lat, lat[1:])):
        raise ValueError("list the latencies fastest first, each once")
    windows, = _prepare([windows], workers)
    bounds = [w["bounds"] for w in windows]
    for i, (c, lo, hi) in enumerate(bounds):
        for c2, lo2, hi2 in bounds[:i]:
            if c == c2 and lo < hi2 and lo2 < hi:
                raise ValueError(f"window {windows[i]['window'].get('label')!r} repeats blocks of another: "
                                 "they would count twice")
    size = cfg.get("bucket_s", 60)
    runs = kit._map([{**w, "strategy": cfg["strategy"], "params": cfg.get("params", {}),
                      "simulate": {**cfg.get("simulate", {}), "latency": k}, "funding": rates, "bucket_s": size}
                     for w in windows for k in lat], workers, _run, _stretch)
    rows = []
    for i, k in enumerate(lat):
        mine = runs[i::len(lat)]
        # A stretch of N blocks contributes N-1 measured intervals. There is
        # no observed delay from one independent run to the next.
        intervals = sum(r["_intervals"] for r in mine)
        fills = sum(r["fills"] for r in mine)
        fixed = isinstance(k, int) and not isinstance(k, bool)
        rows.append({"latency": hyperghost.Delays.from_dict(k).describe() if isinstance(k, dict) else k,
                     "delay_ms": k * 1000 * sum(r["seconds"] for r in mine) / intervals if fixed and intervals else None,
                     **_judge(_together(mine), size, traded=bool(fills)), "fills": fills,
                     "windows": [_row(r) for r in mine]})

    def run_of(good):
        n = next((i for i, r in enumerate(rows) if not good(r)), len(rows))
        return rows[n - 1]["latency"] if n else None, n

    best, n = run_of(lambda r: r["net"] > 0)
    clear, _ = run_of(lambda r: r["verdict"] == "profit")
    again = [r["latency"] for r in rows[n:] if r["net"] > 0]
    caveats = []
    if again:
        names = [repr(hyperghost.Delays.from_dict(k)) if isinstance(k, dict) else str(k)
                 for k, r in zip(lat[n:], rows[n:]) if r["net"] > 0]
        caveats.append(f"It makes money again at {'slower delays' if whole else 'delays listed later'} "
                       f"[{', '.join(names)}]: the differences between delays are mostly noise, so read no "
                       "break-even from this data.")
    if rows[0]["verdict"] == "loss":
        caveats.append("At the fastest delay the loss is larger than chance explains, so there is no break-even "
                       "delay in this data.")
    elif clear is None:
        net = rows[0]["net"]
        what = ("nothing traded" if rows[0]["verdict"] == "no_trades" else
                f"the {'profit' if net > 0 else 'loss' if net < 0 else 'result'} cannot be told apart from luck")
        caveats.append(f"At the fastest delay {what}, so the data does not support any break-even delay.")
    return _finish(cfg, rates, [_resolved(w, "run") for w in windows], caveats, runs,
                   {"break_even": best, "reached_end": n == len(rows), "clear_to": clear,
                    "profitable_again": again, "rows": rows}, out)


def _bootstrap_buckets(buckets, bucket_s, times, whole_days):
    """Group the original returns without rounding away part of the net."""
    if not whole_days and times == 1:
        return buckets
    from fractions import Fraction

    def exact(values):
        # Float denominators are powers of two. Widen the integer scale
        # only when needed, without a second pass or a per-bucket copy.
        value = bits = 0
        for x in values:
            if x:
                p, q = x.as_integer_ratio()
                shift = q.bit_length() - 1
                if shift > bits:
                    value <<= shift - bits
                    bits = shift
                value += p << (bits - shift)
        return Fraction(value, 1 << bits)

    if whole_days:
        return _days(buckets, bucket_s, total=exact)[0]
    return _merge(buckets, times, total=exact)


def _best_of_many(series, seed=0, draws=2000):
    """What the best of several variants earns by luck alone.

    White's reality check (Econometrica, 2000): take each variant's PnL per
    bucket, remove its average so none has an edge, draw buckets with
    replacement, the same ones for every variant, and keep the best total.
    Drawing them together keeps variants that trade alike from counting as
    separate tries. Returns the average best total and the share of draws
    whose best total reaches the best one observed.

    The average is exactly zero for one variant and never below zero for
    several: each centered total averages zero, and the largest of them
    cannot average less. The mean of a finite number of draws can."""
    from collections import Counter
    from operator import itemgetter

    keys = sorted(set().union(*series))
    n = len(keys)
    # Centering on the sample's own average loses one degree of freedom.
    widen = math.sqrt(n / (n - 1))
    # Each draw takes n buckets. Subtract one copy of each bucket
    # from its count to center exactly, then widen only the final total.
    # Binary floats share a power-of-two denominator. Integer units keep
    # tied draws tied even when products or partial sums would round.
    scale = max(x.as_integer_ratio()[1] for s in series for x in s.values())
    rows = set()
    best = -math.inf
    for s in series:
        units = []
        for k in keys:
            p, q = s.get(k, 0).as_integer_ratio()
            units.append(p * (scale // q))
        best = max(best, sum(units))
        # Counts sum to zero, so a constant shift is the same variant.
        base = Counter(units).most_common(1)[0][0]
        rows.add(tuple(x - base for x in units))
    best /= scale
    # The most common return is now zero. For quiet paths gather just
    # the counts that can contribute, keeping every bucket in the draw.
    dense, sparse, single = [], [], []
    flat = False
    for row in rows:
        keep = [i for i, x in enumerate(row) if x]
        if not keep:
            flat = True
        elif len(keep) == 1:
            single.append((keep[0], row[keep[0]]))
        elif len(keep) < n // 2:
            take = itemgetter(*keep)
            sparse.append((take, take(row)))
        else:
            dense.append(row)
    # When every training path is constant all centered draws are zero.
    if flat and len(rows) == 1:
        return 0.0, 1.0 if best <= 0 else 1 / (draws + 1)
    indices = list(range(n))
    dot = getattr(math, "sumprod", lambda a, b: sum(map(mul, a, b)))
    rng = random.Random(seed)
    tops = []
    for _ in range(draws):
        w = [-1] * n
        for i in rng.choices(indices, k=n):
            w[i] += 1
        top = max((dot(w, r) for r in dense), default=-math.inf)
        if flat:
            top = max(0, top)
        for i, x in single:
            top = max(top, w[i] * x)
        for take, row in sparse:
            top = max(top, dot(take(w), row))
        tops.append(widen * (top / scale))
    luck = 0.0 if len(rows) == 1 else max(0.0, mean(tops))
    return luck, (1 + sum(t >= best for t in tops)) / (draws + 1)


def walk_forward(config, *, workers: int | None = None, out: str | os.PathLike | None = None) -> dict:
    """Tune a strategy on one stretch of data, test it on the next, move
    forward and repeat.

    ``config`` is a dict or the path of a JSON file::

        {"strategy": "inventory_skew",
         "grid": {"size": [0.3, 0.6], "skew": [0, 0.002]},
         "simulate": {"latency": 2, "maker_fee": 0.00015},
         "steps": [{"label": "Mon", "archive": "hl-data/sol-2026-12-14"},
                   {"label": "Tue", "archive": "hl-data/sol-2026-12-15"},
                   {"label": "Wed", "archive": "hl-data/sol-2026-12-16"}],
         "train_steps": 1,        # steps to tune on (default 1)
         "anchored": false,       # true: tune on every earlier step instead
         "bucket_s": 60, "funding": {}}   # optional, see interval() and funding()

    A step is one window of :func:`hyperghost.kit.sweep`, or a list of them
    (several markets over the same hours). Each step must start after the
    one before it ends, in any market. :func:`split_archive` cuts one
    archive into steps. Each run starts flat with a fresh strategy.

    - ``folds``: for each test step, the variant with the highest net PnL on
      the training steps, ``train`` (its result there, with an interval),
      ``best_by_luck`` (what the best of ``variants_tried`` would earn on
      average if none had an edge), ``train_net_marked_down`` (the training
      net less that), ``luck_p`` (how often luck alone does at least as
      well) and ``test``. The three luck fields are None when the training
      steps have fewer than 10 active stretches or neighboring stretches
      still move together at the longest usable length. They come from
      redrawing the stretches of ``train``, and from five days of training
      up from redrawing whole UTC days.
    - ``test``: every test step together, with an interval. This is the
      estimate; the training numbers are not.
    - ``runs``: every run made, one row per variant and window.

    Changing the grid after seeing ``test`` and running again uses the test
    data up: the result is then a training number too.

    ``out`` writes the result, with ``config`` in it, as strict JSON. A
    config that holds ``inf`` or NaN is then refused before any run.
    """
    cfg, rates = _config(config, ("strategy", "grid", "steps"),
                         ("simulate", "train_steps", "anchored", "bucket_s", "funding"), out)
    steps = [s if isinstance(s, list) else [s] for s in cfg["steps"]]
    width, anchored = cfg.get("train_steps", 1), cfg.get("anchored", False)
    if isinstance(width, bool) or not isinstance(width, int) or width < 1:
        raise ValueError("train_steps must be a whole number, at least 1")
    if not isinstance(anchored, bool):
        raise ValueError("anchored must be true or false")
    if len(steps) <= width or not all(steps):
        raise ValueError(f"give more than {width} steps, none empty: {width} to tune on and at least one to test")
    steps = _prepare(steps, workers)
    end = None
    for i, step in enumerate(steps):
        bounds = [w["bounds"] for w in step]
        if len({b[0] for b in bounds}) < len(bounds):
            raise ValueError(f"step {i} has two windows of one market: make them two steps")
        # Block heights are one chain-wide clock, so this holds across markets.
        if end is not None and min(b[1] for b in bounds) < end:
            raise ValueError(f"step {i} starts at block {min(b[1] for b in bounds)}, before the step before it "
                             f"ends at {end}: a test must come after its training, in any market")
        end = max(b[2] for b in bounds)
    variants = list(kit._grid(cfg["grid"]))
    if not variants:
        raise ValueError("the grid is empty")
    size = cfg.get("bucket_s", 60)

    def job(w, p):
        return {**w, "strategy": cfg["strategy"], "params": p, "simulate": cfg.get("simulate", {}),
                "funding": rates, "bucket_s": size}

    # Every step but the last is tuned on sooner or later; the last is only
    # ever a test, so only the variant chosen for it is run there.
    where = [(i, v, w) for i, step in enumerate(steps[:-1]) for w in step for v in range(len(variants))]
    runs = {}
    for (i, v, _), r in zip(where, kit._map([job(w, variants[v]) for _, v, w in where], workers, _run, _stretch)):
        runs.setdefault((i, v), []).append(r)
    folds, tested = [], []
    for t in range(width, len(steps)):
        train = range(0 if anchored else t - width, t)
        series = [_together([r for i in train for r in runs[i, v]]) for v in range(len(variants))]
        net = [math.fsum(s.values()) for s in series]
        best = max(range(len(variants)), key=lambda v: (net[v], -v))
        if (t, best) not in runs:
            runs[t, best] = kit._map([job(w, variants[best]) for w in steps[t]], workers, _run, _stretch)
        traded = any(r["fills"] for i in train for r in runs[i, best])
        judged = _judge(series[best], size, traded=traded)
        luck = p = None
        if judged["verdict"] not in ("too_short", "no_trades"):
            # From five days up, whole days are redrawn, as the verdict has
            # an interval over days: the stretches of one day share its
            # trend, and drawn apart they call a few good days an edge.
            whole_days = judged["days"] >= _MIN_DAYS
            times = judged["bucket_s"] // size
            luck, p = _best_of_many([_bootstrap_buckets(s, size, times, whole_days)
                                     for s in series])
        test = runs[t, best]
        tested += test
        folds.append({"train_steps": list(train), "test_step": t, "chosen": variants[best], "train": judged,
                      "best_by_luck": luck, "train_net_marked_down": None if luck is None else net[best] - luck,
                      "luck_p": p, "test": _judge(_together(test), size, traded=any(r["fills"] for r in test))})
    rows = [r for k in sorted(runs) for r in runs[k]]
    total = _judge(_together(tested), size, traded=any(r["fills"] for r in tested))
    return _finish(
        cfg, rates,
        [{**_resolved(w, "train" if i < width else "test" if i == len(steps) - 1 else "test, then train"),
          "step": i} for i, step in enumerate(steps) for w in step],
        [f"Each training result is the best of {len(variants)} variants and overstates what follows; only the "
         "test results are an estimate."],
        rows, {"variants_tried": len(variants), "test": total, "folds": folds, "runs": [_row(r) for r in rows]}, out)


def split_archive(path, parts: int) -> list[dict]:
    """Cut one archive (a ``fetch_node`` directory) into ``parts`` consecutive
    windows of about equal numbers of checkpoint intervals, as the ``steps``
    of :func:`walk_forward`."""
    m, paths = kit._archive_paths(path)
    n = len(paths["diffs"])
    if isinstance(parts, bool) or not isinstance(parts, int) or not 1 <= parts <= n:
        raise ValueError(f"parts must be between 1 and {n}, the archive's checkpoint intervals")
    on_disk = {Path(p).name for p in paths["diffs"]}
    span = sorted((f["from"], f["to"]) for f in m["files"]
                  if f["stream"] == "diffs" and Path(f["path"]).name in on_disk)
    cut = [i * n // parts for i in range(parts + 1)]
    return [{"label": f"{m['market']} {span[a][0]}..{span[b - 1][1]}", "archive": os.fspath(path),
             "blocks": [span[a][0], span[b - 1][1]]} for a, b in zip(cut, cut[1:])]
