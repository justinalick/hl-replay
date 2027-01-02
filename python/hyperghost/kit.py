"""A strategy research kit: three baselines, a PnL split, and reproducible
parameter sweeps that report on held-out windows.

::

    from hyperghost import kit
    import hyperghost

    r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
    sim = r.simulate(kit.JoinTouch(size=0.5), latency=2, maker_fee=0.00015)
    kit.decompose(r, sim)         # spread + markout + inventory - fees = net
    kit.delay_range(r, lambda: kit.JoinTouch(size=0.5), delays)   # net PnL over many random delays

    result = kit.sweep("sweep.json")   # the config is saved with the result

The baselines are :class:`JoinTouch`, :class:`InventorySkew` and
:class:`PassiveThenCross`. They are reference points to beat, not
strategies to run: none of them models other traders reacting, and fills
lean conservative (docs/limits.md). For paired execution experiments on
one intent (IOC, slices, passive with fallback), use
:func:`hyperghost.policies.compare`; :class:`PassiveThenCross` is its
``fallback`` arm as a Strategy, so that it can be swept. See docs/kit.md.
"""

from __future__ import annotations

import copy
import hashlib
import importlib
import itertools
import json
import os
from fractions import Fraction
from pathlib import Path

import hyperghost

from . import _hours

__all__ = ["JoinTouch", "InventorySkew", "PassiveThenCross", "BASELINES", "decompose", "delay_range",
           "sweep"]


def _strategy_blocks(value, name):
    """Keep whole numeric exports, without truncating the declared cadence."""
    from operator import index

    error = f"{name} must be a positive integer"
    if isinstance(value, bool) or getattr(getattr(value, "dtype", None), "kind", None) == "b":
        raise ValueError(error)
    try:
        count = index(value)
    except TypeError:
        try:
            count = int(value)
        except (TypeError, ValueError, OverflowError) as exc:
            raise ValueError(error) from exc
        if not isinstance(value, str) and value != count:
            raise ValueError(error)
    if count < 1:
        raise ValueError(error)
    return count


class _Quoter(hyperghost.Strategy):
    """Track own orders and position; subclasses choose the quotes."""

    def __init__(self, size: float, requote: int = 1):
        if not size > 0:
            raise ValueError("size must be positive")
        self.size = float(size)
        self.requote = _strategy_blocks(requote, "requote")
        self.side_of: dict[int, str] = {}
        self._held = Fraction(0)
        self.position = 0.0
        self.calls = 0

    def _book_fills(self, ctx):
        for oid, _px, sz, _liq in ctx.fills:
            # A binary rounding error at the limit can enable another quote.
            size = Fraction(str(sz))
            self._held += size if self.side_of.get(oid) == "bid" else -size
        if ctx.fills:
            self.position = float(self._held)

    def quotes(self, ctx):  # (bid_px or None, ask_px or None)
        raise NotImplementedError

    def on_block(self, ctx):
        self._book_fills(ctx)
        self.calls += 1
        if (self.calls - 1) % self.requote:
            return
        bid, ask = self.quotes(ctx)
        want = {"bid": bid, "ask": ask}
        have = {}
        for oid, (side, px, _left, _ahead) in ctx.resting.items():
            have.setdefault(side, []).append((oid, px))
        for oid, state in ctx.open.items():
            if state == "pending":
                have.setdefault(self.side_of.get(oid), []).append((oid, None))
        for side, px in want.items():
            mine = have.get(side, [])
            if any(p is None for _, p in mine):
                continue  # an order is still on its way
            keep = [o for o, p in mine if px is not None and p == px]
            for o, p in mine:
                if o not in keep:
                    ctx.cancel(o)
            if px is not None and not keep:
                self.side_of[ctx.submit(side, px, self.size, "alo")] = side


class JoinTouch(_Quoter):
    """Rest ``size`` at the best bid and the best ask, and move with them
    every ``requote`` blocks. The simplest market maker: it earns the
    spread when both sides fill and holds whatever inventory the flow
    leaves it."""

    def quotes(self, ctx):
        return ctx.best_bid, ctx.best_ask


class InventorySkew(_Quoter):
    """:class:`JoinTouch` that leans against its inventory: it moves both
    quotes down by ``skew`` price units per unit held when long (and up when
    short), the linear skew of Avellaneda and Stoikov (2008) without the
    volatility term, and stops bidding (or offering) past ``max_position``.
    The quote that adds to the position backs away from the touch; the one
    that reduces it steps inside the spread, but never closer than one
    ``tick`` to the other side, so a post-only quote does not cross (on a
    one-tick spread it stays at the touch). ``tick`` is the market's price
    step, which the skewed prices are rounded to: the default 0.001 suits
    SOL; a price off the market's grid raises."""

    def __init__(self, size: float, skew: float = 0.0, max_position: float = float("inf"),
                 tick: float = 0.001, requote: int = 1):
        super().__init__(size, requote)
        self.skew, self.max_position, self.tick = float(skew), float(max_position), float(tick)
        if not self.tick > 0:
            raise ValueError("tick must be positive")

    def quotes(self, ctx):
        if ctx.best_bid is None or ctx.best_ask is None:
            return None, None
        shift = self.skew * self.position
        r = lambda p: round(round(p / self.tick) * self.tick, 10)
        bid = min(r(ctx.best_bid - shift), r(ctx.best_ask - self.tick))
        ask = max(r(ctx.best_ask - shift), r(ctx.best_bid + self.tick))
        if self.position >= self.max_position:
            bid = None
        if self.position <= -self.max_position:
            ask = None
        return bid, ask


class PassiveThenCross(hyperghost.Strategy):
    """Buy (or sell) ``size`` by resting at the touch for ``patience``
    blocks, then sending what is left as one IOC at ``limit``. The
    ``fallback`` arm of :func:`hyperghost.policies.compare`, as a Strategy,
    started at the first block. The cancel is sent at block ``patience``
    (block 2 when ``patience`` is 1) and the IOC once the cancel has
    landed, ``latency`` blocks later, so the two never overlap."""

    def __init__(self, side: str, size: float, limit: float, patience: int = 50):
        if side not in ("buy", "sell"):
            raise ValueError("side must be 'buy' or 'sell'")
        if not (size > 0 and limit > 0):
            raise ValueError("size and limit must be positive")
        self.side, self.size, self.limit = side, float(size), float(limit)
        self.patience = _strategy_blocks(patience, "patience")
        self.left = float(size)
        self._remaining = None
        self.calls = 0
        self.cancelled = False
        self.crossed = False

    def on_block(self, ctx):
        # Match the accepted parent, including near-grid inputs such
        # as 0.1 + 0.2. All fills here belong to the same intent.
        if self._remaining is None:
            self._remaining, divisor = ctx._size_units(self.size)
            self._scale = int(divisor)
        self._remaining -= ctx._filled_lots
        self.left = self._remaining / self._scale
        self.calls += 1
        book_side = "bid" if self.side == "buy" else "ask"
        if self._remaining <= 0 or self.crossed:
            return
        if self.calls == 1:
            touch = ctx.best_bid if self.side == "buy" else ctx.best_ask
            if touch is not None:
                px = min(touch, self.limit) if self.side == "buy" else max(touch, self.limit)
                ctx.submit(book_side, px, self.size, "alo")
        elif not self.cancelled:
            if self.calls >= self.patience:
                for oid in list(ctx.open):
                    ctx.cancel(oid)
                self.cancelled = True
        elif ctx.resting and ctx.open.keys() == ctx.resting.keys():
            # Still resting: the cancel is on its way, or, with delays that
            # differ, it overtook the order and was lost. A second cancel of
            # an order that is gone does nothing.
            for oid in list(ctx.resting):
                ctx.cancel(oid)
        elif not ctx.open:  # the cancel has landed: nothing of ours rests or is on its way
            if ctx._size_units(self.left)[0] != self._remaining:
                raise ValueError("cannot submit the remaining lot count exactly")
            ctx.submit(book_side, self.limit, self.left, "ioc")
            self.crossed = True


BASELINES = {"join_touch": JoinTouch, "inventory_skew": InventorySkew,
             "passive_then_cross": PassiveThenCross}


def _markout_blocks(value):
    from operator import index

    if not isinstance(value, bool):
        try:
            blocks = index(value)
        except TypeError:
            pass
        else:
            if blocks >= 1:
                return blocks
    raise ValueError("horizon_blocks must be a positive integer")


def _mids(replay, last=None):
    return _project_marks(replay, last, False)[1]


_TOP = hyperghost._Replay.top_of_book
_BLOCKS = hyperghost._Replay.blocks


def _project_marks(replay, last, with_times):
    # Adapters and overrides can supply their own view of the book.
    if (type(replay) in (hyperghost.OxfordReplay, hyperghost.NodeReplay)
            and getattr(replay.top_of_book, "__func__", None) is _TOP
            and getattr(replay.blocks, "__func__", None) is _BLOCKS
            and hasattr(replay._session, "_marks")):
        return replay._session._marks(last, with_times)
    top = replay.top_of_book()
    return (top["ts_ns"].to_list() if with_times else []), _mids_from_top(top, last)


def _mids_from_top(t, last):
    out = []
    for b, a in zip(t["bid_px_0"].to_list(), t["ask_px_0"].to_list()):
        if b and a and b < a:
            last = (b + a) / 2
        out.append(last)
    return out


def _seed_mid(replay):
    """Best prices seen by on_start, before the first block updates them."""
    bounds = replay._session.node_bounds
    if bounds:
        levels = replay.l2_at(depth=1, block=bounds[0])
    else:
        start = replay._first_last()[1]
        if not start:
            return None
        levels = replay.l2_at(depth=1, time_ns=start - 1)
    prices = dict(zip(levels["side"], levels["px"]))
    bid, ask = prices.get("bid"), prices.get("ask")
    return (bid + ask) / 2 if bid and ask and bid < ask else None


def decompose(replay, sim, *, horizon_blocks: int = 10, mids: list | None = None, seed_mid=None) -> dict:
    """Split a simulation's PnL (in quote currency) into where it came from.

    For each fill of size q at price p on side s (+1 buy, -1 sell), with m0
    the mid before the fill's block, mh the mid ``horizon_blocks`` blocks
    later and M the final mark:

    - ``spread`` = sum s * (m0 - p) * q, what the fill earned against the mid;
    - ``markout`` = sum s * (mh - m0) * q, how the mid moved against it soon after;
    - ``inventory`` = sum s * (M - mh) * q, what holding the position did after that;
    - ``fees`` = maker, taker and post-only priority fees paid (a rebate is negative).

    A fill fewer than ``horizon_blocks`` blocks before the end has no mid
    that far ahead: its ``mh`` is the last block's mid, a shorter horizon,
    and ``horizon_truncated`` counts such fills. With many of them,
    ``markout`` understates what a full horizon would show; use a shorter
    horizon or a longer window.

    ``spread + markout + inventory - fees`` is ``sim.pnl["net"]``; ``check``
    is the difference (rounding only). Blocks count those that touch the
    coin, as in ``sim.fills["block"]``. Mids are carried forward over blocks
    with one side empty. For :func:`hyperghost.simulate_segments`, pass
    ``replay=None`` and ``mids`` collected from each window. For a fill
    before any prior block has a mid, also supply ``seed_mid``, the midpoint
    seen by ``on_start``. A sweep collects both automatically.
    """
    h = _markout_blocks(horizon_blocks)
    recorded = getattr(sim, "assumptions", {})
    window = recorded.get("window")
    if replay is not None and recorded:
        if recorded.get("market") != replay._coin:
            raise ValueError("simulation market differs from the replay market")
        fields = ("first_height", "first_ts_ns", "last_height", "last_ts_ns")
        if window is not None and tuple(window[k] for k in fields) != replay._first_last():
            raise ValueError("simulation window differs from the replay window")
    if mids is None:
        mids = _mids(replay)
    if window is not None and window["blocks"] != len(mids):
        raise ValueError("midpoints must cover the same number of blocks as the simulation")
    pnl = sim.pnl
    mark = pnl.get("mark")
    out = {"spread": 0.0, "markout": 0.0, "inventory": 0.0, "fees": float(pnl["fees"]),
           "fills": sim.fills.height, "horizon_blocks": h, "horizon_truncated": 0}
    f = sim.fills
    for i, side, px, sz in zip(f["block"], f["side"], f["px"], f["sz"]):
        s = 1.0 if side == "bid" else -1.0
        m0 = mids[i - 1] if i else None
        if m0 is None:
            if seed_mid is None and replay is not None:
                seed_mid = _seed_mid(replay)
            m0 = seed_mid
        mh = mids[min(i + h, len(mids) - 1)]
        out["horizon_truncated"] += i + h > len(mids) - 1
        if m0 is None or mh is None or mark is None:
            raise ValueError(f"no mid at block {i}: cannot split this simulation")
        out["spread"] += s * (m0 - px) * sz
        out["markout"] += s * (mh - m0) * sz
        out["inventory"] += s * (mark - mh) * sz
    out["net"] = out["spread"] + out["markout"] + out["inventory"] - out["fees"]
    out["check"] = out["net"] - float(pnl["net"])
    out["position"] = float(pnl["position"])
    return out


def delay_range(data, make_strategy, delays, *, runs: int = 100, seed: int = 0, **options) -> dict:
    """How far the luck of order delays alone moves a strategy's result:
    simulate it ``runs`` times, with delays drawn anew each time.

    ``data`` is a replay, or a function that returns fresh windows for
    :func:`hyperghost.simulate_segments` at every call. ``make_strategy`` is
    a function that returns a fresh strategy, since a strategy keeps state.
    ``delays`` is a :class:`hyperghost.Delays` with drawn delays;
    ``options`` go to ``simulate``. Runs use the seeds ``seed``,
    ``seed + 1`` and so on, and two strategies run with the same seeds face
    the same moments, so compare them seed by seed.

    Returns ``runs``, a frame with one row per seed (``seed``, ``net``,
    ``gross``, ``fees``, ``position``, ``fills``); ``net``, its ``mean``,
    ``min``, ``p5``, ``p50``, ``p95`` and ``max`` (nearest rank);
    ``losing``, the share of runs with a net loss; and ``constant``, the net
    with every kind of action at its median delay (``p50``) and at its 90th
    percentile (``p90``), as a single number would have been reported.

    The range is not a confidence interval for the strategy's profit. Every
    run sees the same market window: another day would move the result by
    more than delay luck does, or in another direction, and nothing here
    says by how much.
    """
    from operator import index

    import polars as pl

    if isinstance(delays, dict):
        delays = hyperghost.Delays.from_dict(delays)
    if not isinstance(delays, hyperghost.Delays):
        raise TypeError("delays must be a hyperghost.Delays")
    if not delays.is_random:
        raise ValueError("every delay is constant, so every run would be the same: give measured samples")
    if isinstance(runs, bool) or isinstance(seed, bool):
        raise TypeError("runs and seed must be integers")
    try:
        runs, seed = index(runs), index(seed)
    except TypeError as exc:
        raise TypeError("runs and seed must be integers") from exc
    if runs < 2:
        raise ValueError("runs must be at least 2")
    if seed < 0 or seed + runs > 2**64:
        raise ValueError("every seed must fit an unsigned 64-bit integer")
    taken = {"latency", "seed"} & options.keys()
    if taken:
        raise TypeError(f"delay_range sets {', '.join(sorted(taken))} itself")

    def one(latency, s=0):
        strategy = make_strategy()
        if callable(data):
            sim = hyperghost.simulate_segments(data(), strategy, latency=latency, seed=s, **options)
        else:
            sim = data.simulate(strategy, latency=latency, seed=s, **options)
        if sim.pnl["net"] is None:
            raise ValueError("a position is open at the end and the book has no mid to value it at")
        return sim

    rows = []
    for s in range(seed, seed + runs):
        p = one(delays, s).pnl
        rows.append({"seed": s, **{k: float(p[k]) for k in ("net", "gross", "fees", "position")},
                     "fills": int(p["fills"])})
    net = sorted(r["net"] for r in rows)
    n = len(net)
    rank = lambda pct: net[max(1, -(-pct * n // 100)) - 1]
    # Do not infer a signed seed column from only the first hundred rows.
    schema = {"seed": pl.UInt64} if seed + runs > 2**63 else None
    return {"runs": pl.DataFrame(rows, schema_overrides=schema),
            "net": {"mean": sum(net) / n, "min": net[0], "p5": rank(5), "p50": rank(50),
                    "p95": rank(95), "max": net[-1]},
            "losing": sum(x < 0 for x in net) / n,
            "constant": {k: float(one(delays.at_quantile(q)).pnl["net"])
                         for k, q in (("p50", 0.5), ("p90", 0.9))}}


# --- sweeps ---------------------------------------------------------------

def _strategy_class(name):
    if name in BASELINES:
        return BASELINES[name]
    mod, _, attr = name.partition(":")
    if not attr:
        raise ValueError(f"strategy {name!r}: use one of {sorted(BASELINES)} or 'module:Class'")
    return getattr(importlib.import_module(mod), attr)


def _archive_paths(d, blocks=None):
    """The manifest and NodeReplay paths of an archive window: the intervals
    that are on disk (a ``blocks=`` fetch holds only some) and, with
    ``blocks``, only those overlapping it. They must be consecutive."""
    d = Path(d)
    if not (d / "manifest.json").is_file():
        raise FileNotFoundError(
            f"no archive at {str(d)!r}: fetch it first with hyperghost.data.fetch_node(market, day, dest) "
            f"and give the directory it wrote (dest/<market>-<day>)")
    m = json.loads((d / "manifest.json").read_text())
    by = {s: [f for f in m["files"] if f["stream"] == s] for s in ("diffs", "fills", "statuses", "checkpoint")}
    # The manifest preserves the mirror's file order. Reconstruct the
    # same block order as fetch_node before slicing the parallel streams.
    for stream, rows in by.items():
        key = "height" if stream == "checkpoint" else "from"
        rows.sort(key=lambda f: f.get(key, 0))
    keep = [i for i, f in enumerate(by["diffs"])
            if (d / f["path"]).is_file()
            and (blocks is None or (f["from"] <= blocks[1] and blocks[0] <= f["to"]))]
    if not keep:
        raise ValueError(f"archive {str(d)!r} holds no interval in blocks {blocks}: fetch them with "
                         f"fetch_node(..., blocks=...)")
    if keep != list(range(keep[0], keep[-1] + 1)):
        raise ValueError(f"archive {str(d)!r}: the intervals on disk in blocks {blocks} are not "
                         f"consecutive; use one window per run of consecutive intervals")
    paths = {"coin": m["market"], "sz_decimals": m["sz_decimals"],
             "diffs": [str(d / by["diffs"][i]["path"]) for i in keep],
             "fills": [str(d / by["fills"][i]["path"]) for i in keep],
             "statuses": [str(d / by["statuses"][i]["path"]) for i in keep] if by["statuses"] else None,
             "checkpoints": [str(d / f["path"]) for f in by["checkpoint"][keep[0]:keep[-1] + 2]]}
    first, last = by["diffs"][keep[0]]["from"], by["diffs"][keep[-1]]["to"]
    return {**m, "from_block": first, "to_block": last}, paths


def _resolved(spec, role, *, bounds=None, archive=None):
    """What a window actually read: its market, blocks and, for an archive,
    a SHA-256 over the manifest's SHA-256s of the files it used, so two runs
    of one config can be told apart when the archive on disk changed."""
    market, lo, hi = _bounds(spec) if bounds is None else bounds
    out = {"label": spec.get("label"), "role": role, "market": market, "seed_block": lo, "to_block": hi,
           "files_sha256": None}
    if "july_2026" in spec:
        out["files_sha256"] = _hours.files_sha256(spec)
    if "archive" in spec:
        m, paths = archive if archive is not None else _archive_paths(spec["archive"], spec.get("blocks"))
        used = {Path(x).name for k in ("diffs", "fills", "statuses", "checkpoints") for x in (paths[k] or [])}
        pairs = sorted((f["path"], f.get("sha256")) for f in m["files"] if f["path"] in used)
        out["files_sha256"] = hashlib.sha256(json.dumps(pairs).encode()).hexdigest()
    return out


def _source(spec):
    # Bounds, provenance and simulation must all use the same recording.
    keys = [key for key in ("fixture", "paths", "archive", "july_2026") if key in spec]
    if len(keys) != 1:
        raise ValueError(f"window {spec.get('label')!r}: give exactly one of 'fixture', 'paths', 'archive' or "
                         "'july_2026'")
    return keys[0]


def _load(spec):
    """A NodeReplay from a window spec, or for an archive its paths."""
    source = _source(spec)
    if source == "fixture":
        return hyperghost.NodeReplay(**hyperghost.node_fixture_paths(spec["fixture"]))
    if source == "paths":
        return hyperghost.NodeReplay(**spec["paths"])
    return _archive_paths(spec["archive"], spec.get("blocks"))[1]


def _bounds(spec):
    if _source(spec) == "july_2026":
        return _hours.bounds(spec)
    if _source(spec) == "archive":
        m, _ = _archive_paths(spec["archive"], spec.get("blocks"))
        return m["market"], m["from_block"] - 1, m["to_block"]
    r = _load(spec)
    return r._coin, *r._session.node_bounds


# Only the serial runner can borrow native sessions from preflight. Never
# retain an unbounded list of books or pickle one into a spawned worker.
_PREFLIGHT_BYTES = 128 * 1024 * 1024


def _prepared_report(item, role):
    if "archive_report" in item:
        return {**item["archive_report"], "role": role}
    return _resolved(item["window"], role, bounds=item["bounds"])


def _prepare(spec, budget):
    if "archive" in spec and _source(spec) == "archive":
        # Pin the selected paths and their declared digests together. A
        # later manifest may describe different files under the same label.
        m, paths = _archive_paths(spec["archive"], spec.get("blocks"))
        bounds = m["market"], m["from_block"] - 1, m["to_block"]
        report = _resolved(spec, None, bounds=bounds, archive=(m, paths))
        return {"window": spec, "bounds": bounds, "replay": paths, "archive_report": report}, budget
    if "paths" not in spec and "fixture" not in spec:
        return {"window": spec, "bounds": _bounds(spec)}, budget
    replay = _load(spec)
    job = {"window": spec, "bounds": (replay._coin, *replay._session.node_bounds)}
    if budget:
        size = replay._session.node_buffer_bytes()
        if size <= budget:
            job["replay"] = replay
            budget -= size
    return job, budget


_CACHE: dict = {}
# The numeric fields of a sweep row, any of which ``select`` can maximize.
_SELECTABLE = frozenset({"net", "gross", "fees", "position", "spread", "markout", "inventory", "fills", "blocks"})


class _SegmentMarks:
    def __init__(self):
        self.mids = []
        self.seed = None

    def collect(self, windows):
        first = True
        for w in windows:
            if first:
                first = False
                self.seed = _seed_mid(w)
            self.mids.extend(_mids(w, self.mids[-1] if self.mids else None))
            yield w
            del w

    def split(self, sim, job):
        return decompose(None, sim, horizon_blocks=job["horizon_blocks"], mids=self.mids, seed_mid=self.seed)


def _stretch(windows, jobs):
    """Every variant of ``jobs`` over one stretch of July 2026 hours."""
    marks = _SegmentMarks()
    sims = _simulate_together(marks.collect(windows), jobs)
    return [_numbers(sim, marks.split(sim, job))
            for sim, job in zip(sims, jobs)]


def _simulate_together(windows, jobs):
    """One simulation per job over one pass of ``windows``. The jobs differ
    in strategy and in latency at most."""
    opts = dict(jobs[0]["simulate"])
    opts.pop("latency", None)
    return hyperghost._segments(
        windows, [(_strategy_class(j["strategy"])(**copy.deepcopy(j["params"])), j["simulate"].get("latency", 1))
                  for j in jobs],
        **opts)


def _numbers(sim, parts):
    return {"fills": sim.fills.height, "blocks": sim.blocks,
            **{k: float(sim.pnl[k]) for k in ("net", "gross", "fees", "position")},
            **{k: parts[k] for k in ("spread", "markout", "inventory", "horizon_truncated")}}


def _checked_segments(paths, bounds):
    """Check the verified checkpoints against the window used for holdout."""
    from . import data

    if bounds is None:
        yield from data.node_segments(paths)
        return
    market, expected, end = bounds
    i = 0
    for segment in data.node_segments(paths):
        i += 1
        lo, hi = segment._session.node_bounds
        if (segment._coin != market or lo != expected or hi > end
                or (i == len(paths["diffs"]) and hi != end)):
            raise ValueError("archive bounds differ from the preflight window")
        expected = hi
        yield segment
        del segment


def _run(job, *, cache=_CACHE):
    """One variant on one window, in a worker process."""
    key = json.dumps(job["window"], sort_keys=True)
    if key not in cache:
        cache.clear()  # one window per worker at a time
        r = job["replay"] if "replay" in job else _load(job["window"])
        cache[key] = (r, None if isinstance(r, dict) else _mids(r))
    r, marks = cache[key]
    if marks is not None and "bounds" in job and (r._coin, *r._session.node_bounds) != job["bounds"]:
        raise ValueError("window bounds changed after preflight")
    # Nested JSON settings can be shared across variants, rows and the saved config.
    strat = _strategy_class(job["strategy"])(**copy.deepcopy(job["params"]))
    opts = dict(job["simulate"])
    if isinstance(r, dict):  # an archive: stream it, one interval in memory
        collected = _SegmentMarks()
        windows = _checked_segments(r, job.get("bounds"))
        sim = hyperghost.simulate_segments(collected.collect(windows), strat, **opts)
        parts = collected.split(sim, job)
    else:
        sim = r.simulate(strat, **opts)
        parts = decompose(r, sim, horizon_blocks=job["horizon_blocks"], mids=marks)
    return {"window": job["window"].get("label"), "params": job["params"], **_numbers(sim, parts)}


def _grid(grid):
    keys = sorted(grid)

    # Sweep sums rows by JSON parameters. Repeating a value would
    # multiply that variant's score across every training window.
    def distinct(options):
        seen = set()
        for option in options:
            key = json.dumps(option, sort_keys=True)
            if key not in seen:
                seen.add(key)
                yield option

    for values in itertools.product(*(distinct(grid[k]) for k in keys)):
        yield dict(zip(keys, values))


def _strict_config(cfg) -> None:
    """Refuse a config that strict JSON cannot hold. A result holds its
    config, and `json.dumps` writes inf and NaN as `Infinity` and `NaN`,
    which no strict parser reads. Called before the first run, not when the
    file is written and every run has been made."""
    try:
        json.dumps(cfg, allow_nan=False)
    except ValueError:
        raise ValueError("the config holds a number that is not finite (inf or NaN), and the result file "
                         "is strict JSON, which has none: leave that setting out to get its default, give "
                         "a large number, or run without 'out'") from None


def sweep(config, *, workers: int | None = None, out: str | os.PathLike | None = None) -> dict:
    """Run every variant of a strategy over training windows in parallel,
    choose one on them, and report it on held-out windows.

    ``config`` is a dict or the path of a JSON file::

        {"strategy": "inventory_skew",            # a BASELINES name or "module:Class"
         "grid": {"size": [0.5, 1], "skew": [0, 0.002]},
         "simulate": {"latency": 2, "maker_fee": 0.00015, "taker_fee": 0.00045},
         "select": "net",                          # the training metric to maximize
         "horizon_blocks": 10,                     # markout horizon of decompose
         "train": [{"label": "2026-12-16 BTC", "archive": "hl-data/btc-2026-12-16"}],
         "test":  [{"label": "2026-12-17 BTC", "archive": "hl-data/btc-2026-12-17"}]}

    A window is ``{"fixture": "SOL"}``, ``{"paths": <NodeReplay arguments>}``,
    ``{"july_2026": "SOL", "start": "2026-07-19T00:00Z", "hours": 24,
    "dir": "july"}`` (hours fetched with
    :func:`hyperghost.data.fetch_july_2026_hours`, run as one where they can
    be joined; the row's ``stretches`` and ``left_out`` and a caveat say where
    not) or ``{"archive": <a fetch_node directory>}`` (streamed interval by
    interval; add ``"blocks": [from, to]`` to use only the intervals that
    overlap them, so one day can give a training and a test window; a
    ``blocks=`` fetch is used for the intervals it holds). Relative paths
    are read from the working directory. Test windows must start at or after
    the end of every training window, in any market (block heights are one
    chain-wide clock). Within training and within testing, two windows of
    one market must not repeat blocks. The result holds the config and its SHA-256, every
    training row, the chosen parameters, the held-out rows of the chosen
    variant only, ``windows`` (the market and blocks each window read and,
    for archives, a SHA-256 of the files used), and ``variants_tried``: report it with any result, since
    the best of many variants is biased upward. Running the saved
    ``config`` again gives the same rows. With ``out``, the result is
    written there as strict JSON, so a config that holds inf or NaN is
    refused before the first run.

    With ``workers=1``, preflight can retain verified node recordings for
    this call (up to 128 MiB of estimated native buffers). Strategies and
    their simulations are fresh for each variant. Archive segments still
    stream one at a time. Keep recording files unchanged during a sweep.
    """
    if not isinstance(config, dict):
        config = json.loads(Path(config).read_text())
    cfg = json.loads(json.dumps(config))  # plain JSON, a copy
    if out is not None:
        _strict_config(cfg)
    for k in ("strategy", "grid", "train", "test"):
        if k not in cfg:
            raise ValueError(f"the sweep config needs {k!r} (see hyperghost.kit.sweep)")
    if not cfg["test"]:
        raise ValueError("give at least one held-out test window: a result chosen and reported on "
                         "the same data overstates it")
    if not cfg["train"]:
        raise ValueError("give at least one training window: the variant is chosen on them")
    select = cfg.get("select", "net")
    if select not in _SELECTABLE:
        raise ValueError(f"select {select!r} is not a numeric row field: use one of {sorted(_SELECTABLE)}")
    sim_opts = cfg.get("simulate", {})
    horizon = _markout_blocks(cfg.get("horizon_blocks", 10))
    variants = list(_grid(cfg["grid"]))
    if not variants:
        raise ValueError("the grid is empty")
    budget = _PREFLIGHT_BYTES if workers == 1 else 0
    training, held_out = [], []
    for w in cfg["train"]:
        window, budget = _prepare(w, budget)
        training.append(window)
    for w in cfg["test"]:
        window, budget = _prepare(w, budget)
        held_out.append(window)
        c, lo, hi = window["bounds"]
        for prior in training:
            c2, lo2, hi2 = prior["bounds"]
            lab = prior["window"].get("label")
            if c == c2 and lo < hi2 and lo2 < hi:
                raise ValueError(f"test window {w.get('label')!r} overlaps training window {lab!r} "
                                 f"(blocks {max(lo, lo2)}..{min(hi, hi2)}): hold it out")
            # Block heights are one chain-wide clock, so this holds across markets:
            # a test window that starts before a training window ends shares its
            # market conditions (or precedes it), and the choice can see the test.
            if lo < hi2:
                raise ValueError(f"test window {w.get('label')!r} starts at block {lo}, before "
                                 f"training window {lab!r} ends at {hi2}: test windows must come "
                                 "after every training window, in any market")
    # Scores sum all training rows, so overlapping windows would silently
    # give the same blocks extra weight. Check the held-out rows too.
    for role, group in (("train", training), ("test", held_out)):
        ordered = sorted(w["bounds"] for w in group)
        for (market, _, end), (coin, start, stop) in zip(ordered, ordered[1:]):
            if market == coin and start < end:
                raise ValueError(f"{role} windows for {market} overlap at blocks {start + 1}..{min(end, stop)}")
    jobs = [{**w, "strategy": cfg["strategy"], "params": p, "simulate": sim_opts,
             "horizon_blocks": horizon} for w in training for p in variants]
    train = _map(jobs, workers)
    score = {}
    for row in train:
        score.setdefault(json.dumps(row["params"], sort_keys=True), []).append(row[select])
    # max keeps the first tied variant. Looking up each index would scan
    # the grid again and conflate distinct JSON settings such as False and 0.
    best = max(variants, key=lambda p: sum(score[json.dumps(p, sort_keys=True)]))
    test = _map([{**w, "strategy": cfg["strategy"], "params": best, "simulate": sim_opts,
                  "horizon_blocks": horizon} for w in held_out], workers)
    blob = json.dumps(cfg, sort_keys=True).encode()
    result = {
        "schema": 1,
        "hyperghost_version": hyperghost.__version__,
        "config": cfg,
        "config_sha256": hashlib.sha256(blob).hexdigest(),
        "variants_tried": len(variants),
        "windows": [_prepared_report(w, role)
                    for role, group in (("train", training), ("test", held_out)) for w in group],
        "selected_on": select,
        "chosen": best,
        "train": train,
        "test": test,
        "caveats": [
            f"The chosen variant is the best of {len(variants)} on the training windows; only the "
            "test rows are an estimate, and they too vary from day to day.",
            "Fills lean conservative and other traders do not react (docs/limits.md).",
            *_hours.caveats(train + test),
            *_option_caveats(sim_opts),
        ],
    }
    if out is not None:
        Path(out).write_text(json.dumps(result, indent=1, allow_nan=False) + "\n")
    return result


def _option_caveats(options, latencies=()) -> list[str]:
    """What the options of ``simulate`` add to the caveats of a config's
    result: ``Simulation.caveats`` belongs to one run and is not kept."""
    out = []
    if any(isinstance(k, dict) and hyperghost.Delays.from_dict(k).is_random
           for k in (options.get("latency"), *latencies)):
        out.append("Order delays were drawn once, with one seed for every run: comparisons are fair, but each "
                   "number is one draw. Change \"seed\", or use kit.delay_range, to see how far delay luck moves "
                   "it (docs/random-delays.md).")
    if options.get("flow") == "per_order":
        out.append("With flow=\"per_order\", orders open together on one side can fill on the same traded lots, so "
                   "a strategy with several of them reads too good (docs/limits.md).")
    return out


def _batch(jobs, run, stretch, *, cache=None):
    """The rows of jobs that share a window, or of one job."""
    if "july_2026" in jobs[0]["window"]:
        return _hours.run(jobs, stretch)
    return [run(j) if cache is None else run(j, cache=cache) for j in jobs]


def _map(jobs, workers, run=_run, stretch=_stretch):
    """A row per job, in order. Jobs on one july_2026 window run together,
    since loading its hours takes far longer than simulating them."""
    batches, of = [], {}
    for i, j in enumerate(jobs):
        key = json.dumps(j["window"], sort_keys=True) if "july_2026" in j["window"] else i
        if key not in of:
            of[key] = len(batches)
            batches.append([])
        batches[of[key]].append(i)
    todo = [[jobs[i] for i in b] for b in batches]
    if workers == 1 or len(todo) == 1:
        # A spawned worker exits after this batch. Give in-process runs
        # the same lifetime, even when a later call reuses the path.
        cache = {}
        done = [_batch(b, run, stretch, cache=cache) for b in todo]
    else:
        import multiprocessing as mp
        from concurrent.futures import ProcessPoolExecutor

        n = workers or min(len(todo), os.cpu_count() or 1)
        with ProcessPoolExecutor(max_workers=n, mp_context=mp.get_context("spawn")) as ex:
            done = list(ex.map(_batch, todo, itertools.repeat(run), itertools.repeat(stretch)))
    rows = [None] * len(jobs)
    for b, some in zip(batches, done):
        for i, row in zip(b, some):
            rows[i] = row
    return rows
