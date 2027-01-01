"""Microstructure metrics as tidy Polars frames, one row per observation.

::

    import hyperghost
    from hyperghost import metrics

    r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths("xyz:GOLD"))
    metrics.order_lifetimes(r)                 # one row per order added in the window
    metrics.cancel_to_fill(r)                  # one row per side
    metrics.depth_survival(r, blocks=20)       # one row per sampled block and side
    metrics.queue_fill_curve(r, horizon_ms=5000)
    metrics.markouts(r, horizons_ms=[1000, 10000])

Every function takes a replay (``NodeReplay`` or ``OxfordReplay``) and
reads only its events, its top of book and its seed book: never an
address. There are no wallet-level labels, and none can be added from
these frames. The definitions, the hand-computed tests and the limit of
each metric are in docs/metrics.md; each function's docstring repeats
them. Times are block times in nanoseconds; blocks are the blocks that
touch the coin.
"""

from __future__ import annotations

from bisect import bisect_left
from decimal import MAX_PREC, Context, Decimal
from fractions import Fraction
from math import ceil

import polars as pl

__all__ = ["order_lifetimes", "cancel_to_fill", "depth_survival", "queue_fill_curve", "markouts"]


def _events(replay):
    ev = replay.events()
    if not len(ev):
        raise ValueError("the replay has no events")
    return ev


def _frames(replay):
    ev = _events(replay)
    seed = replay.book_at(time_ns=int(ev["ts_ns"][0]) - 1)
    return ev, seed


def order_lifetimes(replay) -> pl.DataFrame:
    """How long each order added in the window rested, and how it ended.

    One row per order whose add is in the window: ``oid``, ``side``,
    ``px`` (where it was added), ``size`` (added size), ``added_ns``,
    ``ended_ns`` (the removal; null if still resting at the end),
    ``lifetime_ms``, ``end`` (``fill``: removed by a fill; ``cancel``;
    ``system_cancel``; ``unknown``: removed with no order status to say
    why; ``open``: still resting) and ``filled`` (size traded before it
    ended).

    Limit: orders resting at the seed checkpoint are left out, because
    their start is not in the data, so long-lived orders are
    under-represented and the median is biased down. An order that
    rests past the window's end is ``open`` with a null lifetime
    (right-censored): do not drop those rows when estimating a survival
    curve. Without order statuses (``statuses=`` on NodeReplay) every
    cancel is ``unknown``.
    """
    return _lifetimes(_events(replay))


def _lifetimes(ev: pl.DataFrame) -> pl.DataFrame:
    # Generation zero belongs to the seed. Every add begins a new lifetime,
    # even when it shares a timestamp with the preceding removal.
    ev = ev.with_columns((pl.col("kind") == "add").cast(pl.UInt64).cum_sum().over("oid").alias("_generation"))
    keys = ["oid", "_generation"]
    adds = ev.filter(pl.col("kind") == "add").group_by(*keys).agg(
        pl.col("side").first(), pl.col("px").first(), pl.col("size_after").first().alias("size"),
        pl.col("ts_ns").first().alias("added_ns"), pl.col("seq").first().alias("_seq"))
    rem = ev.filter(pl.col("kind") == "remove").group_by(*keys).agg(
        pl.col("ts_ns").last().alias("ended_ns"), pl.col("remove_reason").last().alias("end"))
    # Keep partial fills on their displayed lot grid until the final
    # conversion. Subtracting 135.06 from 135.07 as floats loses a lot
    # when the caller filters for at least 0.01 traded.
    exact = Context(prec=MAX_PREC, traps=[])
    totals = {}
    fills = ev.filter(pl.col("kind") == "fill").select(*keys, "size_before", "size_after")
    # Preserve the displayed Float32 digits before iter_rows widens
    # them to Python floats. Nonfinite differences propagate as NaN.
    narrow = [c for c in ("size_before", "size_after") if fills.schema[c] == pl.Float32]
    if narrow:
        fills = fills.with_columns(pl.col(narrow).cast(pl.String))
    for oid, generation, before, after in fills.iter_rows():
        if before is None or after is None:
            continue
        key = oid, generation
        size = exact.subtract(Decimal(str(before)), Decimal(str(after)))
        totals[key] = exact.add(totals.get(key, 0), size)
    filled = pl.DataFrame(
        [(oid, gen, float(size)) for (oid, gen), size in totals.items()],
        orient="row", schema={**fills.select(*keys).schema, "filled": pl.Float64},
    )
    out = (adds.join(rem, on=keys, how="left").join(filled, on=keys, how="left")
           .with_columns(pl.col("end").fill_null("open"), pl.col("filled").fill_null(0.0),
                         ((pl.col("ended_ns") - pl.col("added_ns")) / 1e6).alias("lifetime_ms"))
           .sort("_seq").drop("_seq"))
    return out.select("oid", "side", "px", "size", "added_ns", "ended_ns", "lifetime_ms", "end", "filled")


def cancel_to_fill(replay) -> pl.DataFrame:
    """Cancels per traded order, by side.

    One row per side: ``adds`` (orders added in the window), ``cancels``
    (orders removed by their owner, ``cancel``, or for an unknown reason,
    ``unknown``), ``traded`` (orders with at least one fill in the
    window, seed orders included), ``fills`` (fill events) and
    ``cancel_to_fill`` = cancels / traded (null if none traded).

    Limit: the ratio counts orders, not size, and an order that is
    modified counts as a cancel and an add. Without order statuses,
    ``cancels`` includes removals the exchange made (expiries, margin,
    self-trade prevention), so it is an upper bound; with statuses,
    ``system_cancel`` is reported apart and not counted.
    """
    return _ctf(_events(replay))


def _ctf(ev: pl.DataFrame) -> pl.DataFrame:
    # When each filled order ID occurs once, every fill identifies a
    # different order. Otherwise label only IDs that traded, keeping adds
    # so repeated partial fills and reused order IDs stay distinct.
    ev = ev.select("side", "kind", "oid", "remove_reason")
    trades = ev.filter(pl.col("kind") == "fill")
    if trades["oid"].n_unique() == trades.height:
        traded_orders = trades
    else:
        # Keep full-width IDs and restore event order after the semi join.
        active = (ev.with_row_index("_row").join(trades.select("oid"), on="oid", how="semi")
                  .sort("_row"))
        generation = (pl.col("kind") == "add").cast(pl.UInt64).cum_sum().over("oid")
        traded_orders = (active.with_columns(generation.alias("_generation"))
                         .filter(pl.col("kind") == "fill")
                         .unique(subset=["side", "oid", "_generation"]))
    rows = []
    for side in ("bid", "ask"):
        e = ev.filter(pl.col("side") == side)
        rem = e.filter(pl.col("kind") == "remove")
        cancels = rem.filter(pl.col("remove_reason").is_in(["cancel", "unknown"])).height
        system = rem.filter(pl.col("remove_reason") == "system_cancel").height
        fills = trades.filter(pl.col("side") == side)
        traded = traded_orders.filter(pl.col("side") == side).height
        rows.append({"side": side, "adds": e.filter(pl.col("kind") == "add").height,
                     "cancels": cancels, "system_cancels": system, "traded": traded,
                     "fills": fills.height,
                     "cancel_to_fill": cancels / traded if traded else None})
    return pl.DataFrame(rows, schema_overrides={"cancel_to_fill": pl.Float64})


class _Book:
    """A price-time book rebuilt from the seed and the events in stream
    order: enough for queue position and for which orders rest where."""

    def __init__(self, seed: pl.DataFrame):
        self.levels = {"bid": {}, "ask": {}}  # px -> {oid: size}, in queue order
        self.where = {}
        for side, px, sz, oid in seed.select("side", "px", "sz", "oid").iter_rows():
            self.levels[side].setdefault(px, {})[oid] = sz
            self.where[oid] = (side, px)

    def apply(self, kind, oid, side, px, after, before_oid=None):
        if kind == "add":
            lvl = self.levels[side].setdefault(px, {})
            if before_oid is None:
                lvl[oid] = after
            else:  # placed directly in front of before_oid (post-only priority)
                items = list(lvl.items())
                k = next(i for i, (o, _) in enumerate(items) if o == before_oid)
                items.insert(k, (oid, after))
                lvl.clear()
                lvl.update(items)
            self.where[oid] = (side, px)
        elif kind in ("fill", "resize"):
            s, p = self.where[oid]
            self.levels[s][p][oid] = after
        elif kind == "remove":
            s, p = self.where.pop(oid)
            lvl = self.levels[s][p]
            del lvl[oid]
            if not lvl:
                del self.levels[s][p]

    def best(self, side, k):
        """Orders on the best ``k`` levels: {oid: size}."""
        pxs = sorted(self.levels[side], reverse=(side == "bid"))[:k]
        out = {}
        for p in pxs:
            out.update(self.levels[side][p])
        return out

    def size(self, oid):
        w = self.where.get(oid)
        return 0.0 if w is None else self.levels[w[0]][w[1]][oid]


class _QueueBook(_Book):
    """Cache decimal depth only on levels where we observe a tail add."""

    def __init__(self, seed):
        super().__init__(seed)
        self.totals = {}
        self.exact = Context(prec=MAX_PREC)

    def apply(self, kind, oid, side, px, after, before_oid=None):
        if kind not in ("add", "fill", "resize", "remove"):
            return
        key = (side, px) if kind == "add" else self.where[oid]
        if key in self.totals:
            depth = self.totals[key]
            # A custom frame may overwrite a resting size in place.
            if kind != "add" or self.where.get(oid) == key:
                depth = self.exact.subtract(depth, Decimal(str(self.size(oid))))
            if kind != "remove":
                depth = self.exact.add(depth, Decimal(str(after)))
            self.totals[key] = depth
        super().apply(kind, oid, side, px, after, before_oid)
        if kind == "remove" and key[1] not in self.levels[key[0]]:
            self.totals.pop(key, None)

    def ahead(self, oid):
        key = self.where[oid]
        level = self.levels[key[0]][key[1]]
        tail = next(reversed(level)) == oid
        if tail and key in self.totals:
            return float(self.exact.subtract(self.totals[key], Decimal(str(level[oid]))))
        # Decimal display sizes keep 0.1 + 0.2 tied with a single 0.3.
        total = Decimal(0)
        for o, sz in level.items():
            if o == oid:
                if tail:
                    self.totals[key] = self.exact.add(total, Decimal(str(sz)))
                return float(total)
            total = self.exact.add(total, Decimal(str(sz)))
        raise KeyError(oid)


def _ib(ev):
    """The insert_before column, or nulls for frames without it."""
    if "insert_before" in ev.columns:
        return pl.col("insert_before")
    return pl.lit(None, dtype=pl.Int64).alias("insert_before")


def _blocks(ev):
    """(ts_ns, first row, end row) of each block, from the events."""
    ts = ev["ts_ns"].to_list()
    height = ev["height"].to_list() if "height" in ev.columns else None
    starts = [0] + [i for i in range(1, len(ts))
                    if ts[i] != ts[i - 1] or (height is not None and height[i] != height[i - 1])]
    return [(ts[a], a, b) for a, b in zip(starts, starts[1:] + [len(ts)])]


def depth_survival(replay, *, blocks: int = 10, levels: int = 1, every: int = 1) -> pl.DataFrame:
    """How much of the depth shown now is still there ``blocks`` blocks later.

    For every ``every``-th block b with at least ``blocks`` blocks after
    it, and each side: ``depth`` is the size resting on the best
    ``levels`` price levels after block b, and ``surviving`` is how much
    of that same size, order by order, still rests (anywhere in the book)
    after block b + ``blocks``: min(size then, size later) summed over
    the orders. ``share`` = surviving / depth. Columns: ``ts_ns``,
    ``block`` (index), ``side``, ``depth``, ``surviving``, ``share``.

    Limit: an order that is cancelled and re-placed at the same price
    counts as gone, so quoting strategies that refresh their orders show
    low survival though the depth looks stable; compare with the L2 size.
    A block here is one that touches the coin, so N blocks is a varying
    span of time.
    """
    from operator import index

    counts = blocks, levels, every
    if any(isinstance(n, bool) for n in counts):
        raise ValueError("blocks, levels and every must be integers")
    try:
        blocks, levels, every = map(index, counts)
    except TypeError as exc:
        raise ValueError("blocks, levels and every must be integers") from exc
    if blocks < 1 or levels < 1 or every < 1:
        raise ValueError("blocks, levels and every must be at least 1")
    from . import NodeReplay, OxfordReplay

    if type(replay) in (NodeReplay, OxfordReplay):
        from sys import maxsize

        samples = replay._session.depth_samples(min(blocks, maxsize), min(levels, maxsize), min(every, maxsize))
        rows = [(ts, i, side, sum(start), sum(end))
                for batch in samples for ts, i, side, start, end in batch]
        return _survival_frame(rows)
    ev, seed = _frames(replay)
    return _survival(ev, seed, blocks, levels, every)


def _survival(ev, seed, n, levels, every):
    book = _Book(seed)
    rows_ev = ev.select("kind", "oid", "side", "px", "size_after", _ib(ev)).rows()
    bl = _blocks(ev)
    births = {}  # current add block, absent for seed orders
    pending = {}  # block index -> [(row of output, side, {oid: size})]
    out = []
    for i, (ts, a, b) in enumerate(bl):
        for kind, oid, side, px, after, ib in rows_ev[a:b]:
            book.apply(kind, oid, side, px, after, ib)
            if kind == "add":
                births[oid] = i
            elif kind == "remove":
                births.pop(oid, None)
        for k, side, snap in pending.pop(i, []):
            out[k]["surviving"] = sum(min(sz, book.size(o)) for o, sz in snap.items()
                                      if births.get(o, -1) <= i - n)
        if i % every == 0 and i + n < len(bl):
            for side in ("bid", "ask"):
                snap = book.best(side, levels)
                out.append({"ts_ns": ts, "block": i, "side": side, "depth": sum(snap.values()),
                            "surviving": None})
                pending.setdefault(i + n, []).append((len(out) - 1, side, snap))
    return _survival_frame(out)


def _survival_frame(out):
    # Native samples are tuples, while event-based samples use named rows.
    wide_clock = any((row["ts_ns"] if isinstance(row, dict) else row[0]) >= 2**63 for row in out)
    df = pl.DataFrame(out, orient="row", schema={
        "ts_ns": pl.UInt64 if wide_clock else pl.Int64, "block": pl.Int64,
        "side": pl.String, "depth": pl.Float64, "surviving": pl.Float64,
    })
    return df.with_columns(pl.when(pl.col("depth") > 0).then(pl.col("surviving") / pl.col("depth"))
                           .alias("share"))


def _horizon_ns(ms):
    # A fill must occur by the floor, but eligibility requires coverage
    # through the ceiling of a fractional nanosecond.
    return (ms if isinstance(ms, int) else Fraction(str(ms))) * 1_000_000


def queue_fill_curve(replay, *, horizon_ms: float = 5000, bins: int = 10) -> pl.DataFrame:
    """Share of orders that trade within ``horizon_ms``, by the size queued
    ahead of them when they were added.

    For every order added in the window at least ``horizon_ms`` before
    its end: ``ahead`` is the size resting before it at its price when it
    joined (price-time priority), and it counts as filled if any of it
    trades within ``horizon_ms`` of its add. Orders are put in ``bins``
    groups of equal count by ``ahead``, except that orders with the same
    ``ahead`` always share a group (many join an empty level, with nothing
    ahead): groups can then differ in count and be fewer than ``bins``.
    Columns: ``bin``, ``ahead_min``, ``ahead_max``, ``orders``, ``filled``,
    ``fill_rate``.

    Limit: real orders, so the curve mixes who placed them: an order
    cancelled a moment after its add never had a chance to fill, which
    lowers every bin. An order that paid for post-only priority is placed
    where the node put it, so its ``ahead`` is small by purchase, not by
    luck; such orders are not told apart in the bins.
    Seed orders are left out (their add is not in the window).
    """
    from operator import index

    error = "horizon_ms must be positive and bins a positive integer"
    if isinstance(horizon_ms, (bool, str, bytes)) or isinstance(bins, bool):
        raise ValueError(error)
    try:
        bins = index(bins)
        h = _horizon_ns(horizon_ms)
    except (TypeError, ValueError, ZeroDivisionError, OverflowError) as exc:
        raise ValueError(error) from exc
    if h <= 0 or bins < 1:
        raise ValueError(error)
    from . import NodeReplay, OxfordReplay

    if type(replay) in (NodeReplay, OxfordReplay) and ceil(h) < 2**64:
        ahead, filled = replay._session.queue_observations(int(h), fractional=h != int(h))
        return _queue_bins(ahead, filled, bins)
    ev, seed = _frames(replay)
    return _curve(ev, seed, h, bins)


def _curve(ev, seed, h, bins):
    book = _QueueBook(seed)
    end = int(ev["ts_ns"].max())
    required, h = ceil(h), int(h)
    pending = {}
    ahead, filled = [], []
    for ts, kind, oid, side, px, after, ib in ev.select("ts_ns", "kind", "oid", "side", "px", "size_after",
                                                        _ib(ev)).iter_rows():
        book.apply(kind, oid, side, px, after, ib)
        if kind == "add" and ts + required <= end:
            pending[oid] = (len(filled), ts)
            ahead.append(book.ahead(oid))
            filled.append(False)
        elif kind == "remove":
            pending.pop(oid, None)
        elif kind == "fill" and oid in pending:
            i, start = pending.pop(oid)
            filled[i] = start <= ts <= start + h
    return _queue_bins(ahead, filled, bins)


def _queue_bins(ahead, filled, bins):
    if not ahead:
        return pl.DataFrame(schema={"bin": pl.Int64, "ahead_min": pl.Float64, "ahead_max": pl.Float64,
                                    "orders": pl.Int64, "filled": pl.Int64, "fill_rate": pl.Float64})
    d = pl.DataFrame({"ahead": ahead, "filled": filled},
                     schema={"ahead": pl.Float64, "filled": pl.Boolean}).sort("ahead")
    # Equal-count bins by rank, with tied orders given the rank of the first
    # of them: orders with the same size ahead are never cut across bins.
    # More bins than orders cannot split any more ties, but multiplying
    # the first rank by an oversized count can wrap the signed bin index.
    bins = min(bins, len(ahead))
    first = pl.col("ahead").rank("min").cast(pl.Int64) - 1
    d = d.with_columns((first * bins // pl.len()).rank("dense").cast(pl.Int64).alias("bin") - 1)
    return (d.group_by("bin", maintain_order=True)
            .agg(pl.col("ahead").min().alias("ahead_min"), pl.col("ahead").max().alias("ahead_max"),
                 pl.len().cast(pl.Int64).alias("orders"), pl.col("filled").sum().cast(pl.Int64).alias("filled"))
            .with_columns((pl.col("filled") / pl.col("orders")).alias("fill_rate")))


def markouts(replay, *, horizons_ms=(1000, 5000, 30000)) -> pl.DataFrame:
    """What each trade was worth to the resting order that took it, some
    time later.

    One row per fill event and horizon: ``ts_ns``, ``oid`` (the resting
    order), ``side`` (its side), ``px``, ``sz`` (size traded),
    ``horizon_ms``, ``mid_after`` (the mid at the last block at or before
    ``ts_ns + horizon``) and ``markout_bps`` = s * (mid_after - px) / px
    * 10,000, with s = +1 for a resting bid and -1 for a resting ask: the
    maker's gain in basis points. A horizon past the window's end gives a
    null mid and markout, and so does one where the book has only one side.

    Limit: the mid is the replayed book's, which every taker of the block
    has already moved, so short horizons include the trade's own impact.
    Fills are maker-side only: the taker's markout is the negative.
    """
    error = "horizons_ms must be an iterable of positive durations"
    if isinstance(horizons_ms, (str, bytes, bytearray)):
        raise ValueError(error)
    hs = []
    try:
        for h in horizons_ms:
            if isinstance(h, (bool, str, bytes)):
                raise ValueError(error)
            hs.append(Fraction(str(h)))
    except (TypeError, ValueError, ZeroDivisionError) as exc:
        raise ValueError(error) from exc
    if not hs or min(hs) <= 0:
        raise ValueError(error)
    from . import NodeReplay, OxfordReplay

    if type(replay) in (NodeReplay, OxfordReplay):
        fills = replay._session.maker_fills()
        if not fills:
            return _markout_frame([])
        return _markout_rows(fills, replay.top_of_book(), hs)
    return _markouts(replay.events(), replay.top_of_book(), hs)


def _markouts(ev, tob, hs):
    from decimal import Context, Decimal, MAX_PREC

    # Adapters only have displayed sizes. Subtract their decimal values
    # once per print, independently of the caller's decimal context.
    exact = Context(prec=MAX_PREC, traps=[])
    events = ev.filter(pl.col("kind") == "fill").select(
        "ts_ns", "oid", "side", "px", "size_before", "size_after")
    # Preserve the displayed Float32 digits before iter_rows widens
    # them to Python floats. Nonfinite differences propagate as NaN.
    narrow = [c for c in ("size_before", "size_after") if events.schema[c] == pl.Float32]
    if narrow:
        events = events.with_columns(pl.col(narrow).cast(pl.String))

    def fills():
        for ts, oid, side, px, before, after in events.iter_rows():
            size = None
            if before is not None and after is not None:
                size = float(exact.subtract(Decimal(str(before)), Decimal(str(after))))
            yield ts, oid, side, px, size

    return _markout_rows(fills(), tob, hs)


def _markout_rows(fills, tob, hs):
    ts = tob["ts_ns"].to_list()
    bids, asks = tob["bid_px_0"].to_list(), tob["ask_px_0"].to_list()
    # Keep the displayed decimal prices exact through the subtraction.
    # A rounded midpoint alone can turn a flat trade into a win or loss.
    exact = Context(prec=MAX_PREC)
    half = Decimal("0.5")
    mids = {}
    last = ts[-1] if ts else None
    # A fractional target can use the preceding tick, but the observation
    # window must still cover the entire horizon, including the fraction.
    horizons = []
    for h in hs:
        ns = Fraction(str(h)) * 1_000_000
        horizons.append((float(h), int(ns), ceil(ns)))
    rows = []
    for t, oid, side, px, sz in fills:
        s = 1.0 if side == "bid" else -1.0
        price = Decimal(str(px))
        for h, ns, required_ns in horizons:
            at = t + ns
            m = None
            if last is not None and t + required_ns <= last:
                k = bisect_left(ts, at + 1) - 1
                if k >= 0 and bids[k] is not None and asks[k] is not None:
                    if k not in mids:
                        total = exact.add(Decimal(str(bids[k])), Decimal(str(asks[k])))
                        mids[k] = exact.multiply(total, half)
                    m = mids[k]
            gain = None if m is None else s * float(exact.subtract(m, price)) / px * 1e4
            rows.append((t, oid, side, px, sz, h, None if m is None else float(m), gain))
    return _markout_frame(rows)


def _markout_frame(rows):
    return pl.DataFrame(rows, orient="row", schema={
        "ts_ns": pl.UInt64 if any(r[0] >= 2**63 for r in rows) else pl.Int64,
        "oid": pl.UInt64 if any(r[1] >= 2**63 for r in rows) else pl.Int64,
        "side": pl.String, "px": pl.Float64, "sz": pl.Float64,
        "horizon_ms": pl.Float64, "mid_after": pl.Float64, "markout_bps": pl.Float64,
    })
