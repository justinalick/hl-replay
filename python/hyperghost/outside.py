"""Outside prices and a hedge on a second market.

A strategy that quotes one Hyperliquid market can also read prices from
somewhere else (Binance, another Hyperliquid coin, your own signal) and
hedge there with taker orders::

    from hyperghost import outside

    binance = outside.Feed(quotes)      # Polars: exch_ns, recv_ns, bid, ask, bid_sz, ask_sz
    sim = outside.simulate(
        replay, MyQuoter(), {"binance": binance},
        hedges={"binance": outside.Hedge(delay_ms=5, fee=0.0004)},
        latency=6, maker_fee=0.00015)
    sim.total["net"]                    # both legs

The point is time. At each block the strategy gets the last price your
machine had **received** by the moment it could act on that block, and
never one received after its order must already have been on its way. See
``docs/outside-prices.md``.
"""

from __future__ import annotations

import math
import numbers
import operator
import threading
from collections.abc import Iterable
from dataclasses import asdict, dataclass
from fractions import Fraction

import polars as pl

import hyperghost

from ._hyperghost import block_clock as _block_clock
from .delays import ACTIONS
from .delays import split as _split_latency

__all__ = ["Feed", "Hedge", "simulate"]

_MS = 1_000_000
# A recording whose node wrote its median block later than this was catching
# up, so its write times are no clock (the limit order-latency uses).
_BEHIND_NS = 2_000 * _MS


def _ns(ms, what: str) -> int:
    if isinstance(ms, bool) or not isinstance(ms, numbers.Real) or ms < 0:
        raise ValueError(f"{what} must be a number of milliseconds, 0 or more")
    try:
        ns = float(ms) * _MS
    except OverflowError as exc:
        raise ValueError(f"{what} is too large to convert to nanoseconds") from exc
    if not math.isfinite(ns):
        raise ValueError(f"{what} is too large to convert to nanoseconds")
    return round(ns)


def _clock(replay, block_seen) -> tuple[list[int], list[int]]:
    """(stamp, seen) in ns of every replayed block."""
    if block_seen != "node":
        delay = _ns(block_seen, "block_seen")
        stamps, _ = _block_clock(replay._session, None)
        return stamps, [t + delay for t in stamps]
    stamps, seen, _ = _node_clock(replay, include_end=False)
    return stamps, seen


def _window_clock(replay, block_seen, segmented):
    """Return visible receipts and a separate holdback for the next file."""
    if segmented and block_seen == "node" and getattr(replay, "_diffs", None) is not None:
        return _node_clock(replay, include_end=True)
    stamps, seen = _clock(replay, block_seen)
    return stamps, seen, 0


def _node_clock(replay, *, include_end):
    hint = "give the delay after the block's stamp in ms instead, such as block_seen=245"
    diffs = getattr(replay, "_diffs", None)
    if diffs is None:
        raise ValueError(f"this data does not say when a node had each block: {hint}")
    if include_end:
        stamps, written = _block_clock(replay._session, diffs, include_end=True)
    else:
        stamps, written = _block_clock(replay._session, diffs)
    if written is None:
        raise ValueError(f"the diffs carry no node write time (local_time): {hint}")
    # A quiet tail must hold back later windows without adding any
    # quote, decision, or sample to this window's write lag.
    end_seen = written.pop() if include_end else 0
    lag = sorted(w - t for w, t in zip(written, stamps))
    if lag and lag[len(lag) // 2] > _BEHIND_NS:
        raise ValueError(
            f"the node wrote its median block {lag[len(lag) // 2] / 1e9:.0f} s after the block's stamp: it "
            f"was catching up, so its write times do not say when you would have seen a block; {hint}")
    if lag and lag[len(lag) // 2] < 0:
        raise ValueError(
            f"the node wrote its median block {-lag[len(lag) // 2] / _MS:.1f} ms before the block's stamp: "
            f"the two clocks disagree, so its write times do not say when you would have seen a block; {hint}")
    return stamps, written, end_seen


class Feed:
    """Prices from outside the replayed market, with the time each arrived.

    ``data`` is a Polars frame with one row per message. Times are ns since
    the Unix epoch:

    - ``recv_ns``: when your machine received it, on the clock of the
      machine that recorded the Hyperliquid data;
    - ``exch_ns``: when the venue stamped it. Needed to hedge on the feed;
    - ``bid``, ``ask`` (and ``bid_sz``, ``ask_sz``): the best quote, needed
      to hedge on the feed. A null is an empty side;
    - any other column, such as a signal of your own.

    Without ``recv_ns``, give ``delay_ms``: every message is then taken as
    received that long after ``exch_ns``. A constant is kinder than a real
    connection, which is slowest when prices move.

    A message received before the venue stamped it, by jitter between the
    two clocks, is moved to its ``exch_ns``, so that no strategy sees it
    early. ``moved_rows`` counts them and ``moved_max_ms`` is the furthest
    one moved. If the median message is early, the feed is refused.
    """

    def __init__(self, data: pl.DataFrame, *, delay_ms: float | None = None) -> None:
        self._discrete = False
        cols = set(data.columns)
        if "recv_ns" in cols:
            if delay_ms is not None:
                raise ValueError("the data has recv_ns: leave delay_ms out")
        elif "exch_ns" not in cols or delay_ms is None:
            raise ValueError("a feed needs recv_ns, or exch_ns and delay_ms")
        for c in ("recv_ns", "exch_ns"):
            if c not in cols:
                continue
            s = data[c]
            if not s.dtype.is_integer() or s.null_count():
                raise ValueError(f"{c} must be integers (ns since the Unix epoch), with no nulls")
            # 2001 to 2096 in ns; seconds, ms and us all fall below.
            if len(s) and not (10**18 <= s.min() and s.max() < 4 * 10**18):
                raise ValueError(f"{c} is not in ns since the Unix epoch: "
                                 "multiply ms by 1_000_000 or us by 1_000")
            data = data.with_columns(pl.col(c).cast(pl.Int64))
        if not data.height:
            raise ValueError("the feed is empty")
        if delay_ms is not None:
            delay_ns = _ns(delay_ms, "delay_ms")
            # Check as Python integers before the Int64 addition can wrap.
            if data["exch_ns"].max() + delay_ns >= 4 * 10**18:
                raise ValueError("delay_ms puts recv_ns outside the supported time range")
            data = data.with_columns(recv_ns=pl.col("exch_ns") + delay_ns)
        prices = [c for c in ("bid", "ask", "bid_sz", "ask_sz") if c in cols]
        data = data.with_columns(pl.col(prices).cast(pl.Float64).fill_nan(None))
        for c in prices:
            low = data[c].min()
            if low is not None and (low < 0 or (low == 0 and c in ("bid", "ask"))
                                    or not math.isfinite(data[c].max())):
                raise ValueError(f"{c} must be positive and finite, or null for an empty side")
        if {"bid", "ask"} <= cols:
            crossed = data.filter(pl.col("bid") > pl.col("ask")).height
            if crossed:
                raise ValueError(f"{crossed} rows have a bid above the ask: drop or fix them")
        self.delay_p50_ms: float | None = None
        self.moved_rows = 0
        self.moved_max_ms = 0.0
        if "exch_ns" in cols:
            lag = data["recv_ns"] - data["exch_ns"]
            self.delay_p50_ms = lag.median() / _MS
            if self.delay_p50_ms < 0:
                raise ValueError(
                    f"the median message was received {-self.delay_p50_ms:.1f} ms before the venue stamped "
                    "it: the two clocks disagree, or the columns are swapped")
            self.moved_rows = int((lag < 0).sum())
            if self.moved_rows:
                self.moved_max_ms = -lag.min() / _MS
                data = data.with_columns(recv_ns=pl.max_horizontal("recv_ns", "exch_ns"))
        self._by_recv = data.sort("recv_ns", maintain_order=True)
        self._recv = self._by_recv["recv_ns"]
        self._venue = None
        if {"exch_ns", "bid", "ask"} <= cols:
            self._venue = data.sort("exch_ns", maintain_order=True)

    @classmethod
    def from_replay(cls, replay, *, block_seen: str | float = "node") -> Feed:
        """The best bid and ask of another Hyperliquid market, one row per
        block that touches it: a ``NodeReplay``, an ``OxfordReplay``, or
        consecutive windows of one market. ``block_seen`` is as in
        :func:`simulate`. A hedge on it fills at the worse of the quotes
        after the last block stamped before it arrives and after the next
        one, since the data does not say where in a block it would land."""
        frames = []
        market = None
        end = None
        last_stamp = last_seen = 0
        segmented = not hasattr(replay, "simulate")
        windows = replay if segmented else [replay]
        for i, r in enumerate(windows):
            if i and r._coin != market:
                raise ValueError(f"a replay feed must cover one market: {market} then {r._coin}")
            market = r._coin
            bounds = r._session.node_bounds
            seed, stop = bounds if bounds is not None else (None, None)
            if i and seed != end:
                raise ValueError("a replay feed needs consecutive windows meeting at a common checkpoint")
            end = stop
            stamps, seen, tail = _window_clock(r, block_seen, segmented)
            # A quiet window still connects the surrounding checkpoints,
            # but there is no book change to publish as a quote.
            if not stamps:
                last_seen = max(last_seen, tail)
                continue
            if stamps[0] < last_stamp:
                raise ValueError("a replay feed needs consecutive windows in block time order")
            # The node clock is monotone inside each file. A late write
            # must also hold back the start of the next file, or sorting
            # on receipt can expose a later block before its predecessor.
            if seen[0] < last_seen:
                seen = [max(t, last_seen) for t in seen]
            last_stamp, last_seen = stamps[-1], max(stamps[-1], seen[-1], tail)
            top = r.top_of_book()
            frames.append(pl.DataFrame({
                "exch_ns": stamps, "recv_ns": seen,
                "bid": top["bid_px_0"], "ask": top["ask_px_0"],
                "bid_sz": top["bid_sz_0"], "ask_sz": top["ask_sz_0"],
            }))
        if not frames:
            raise ValueError("no windows with replayed blocks")
        feed = cls(pl.concat(frames))
        feed._discrete = True
        return feed


@dataclass(frozen=True)
class Hedge:
    """How taker orders on a feed's venue trade.

    ``delay_ms`` is the one-way time from your machine to the venue; the
    fill is known to the strategy the same time after it happens. ``fee``
    is the taker fee as a fraction of notional. A quote older than
    ``max_quote_age_ms`` when the order arrives is a hole in the recording,
    not a price: the order does not fill (status ``"no_quote"``)."""

    delay_ms: float
    fee: float
    max_quote_age_ms: float = 5_000.0

    def __post_init__(self):
        _ns(self.delay_ms, "Hedge.delay_ms")
        _ns(self.max_quote_age_ms, "Hedge.max_quote_age_ms")
        if not math.isfinite(self.fee):
            raise ValueError("Hedge.fee must be finite")
        for name in ("delay_ms", "fee", "max_quote_age_ms"):
            # A NumPy number would not go into the result's JSON.
            if type(getattr(self, name)) not in (int, float):
                object.__setattr__(self, name, float(getattr(self, name)))


class Tick:
    """One message of a feed: its columns as attributes, ``mid``, and
    ``age_ms``, the time since your machine received it."""

    __slots__ = ("_frame", "_row", "age_ms")

    def __init__(self, frame, row, age_ns):
        self._frame, self._row, self.age_ms = frame, row, age_ns / _MS

    def __getattr__(self, name):
        if name.startswith("_") or name not in self._frame.columns:
            raise AttributeError(f"the feed has no column {name!r}")
        return self._frame[name][self._row]

    @property
    def mid(self):
        bid, ask = self.bid, self.ask
        return None if bid is None or ask is None else (bid + ask) / 2


class Context:
    """What a strategy gets in :func:`simulate`: everything
    :class:`hyperghost.Context` has, and

    - ``feeds``: feed name to its last :class:`Tick` received, or None;
    - ``hedge(name, side, sz)``: send a taker order, ``"buy"`` or
      ``"sell"``, to a feed's venue; returns its id;
    - ``hedge_fills``: the answers received since the last call, as dicts
      with the columns of ``sim.hedges``;
    - ``hedge_pending``: id to (name, side, sz) of hedges not answered yet;
    - ``hedge_position``: name to the net size held there, by the answers
      received;
    - ``seen_ns``: when your machine had this block, which is when hedges
      go out; ``prices_ns``: nothing in ``feeds`` or ``hedge_fills`` was
      received after it.
    """

    def __init__(self, base, run, at):
        self._base, self._run = base, run
        self.seen_ns = self.prices_ns = None
        self.feeds = dict.fromkeys(run.feeds)
        self.hedge_fills: list[dict] = []
        if at is not None:
            self.seen_ns, self.prices_ns = run.seen[at], run.prices[at]
            for name, feed in run.feeds.items():
                row = run.rows[name][at]
                if row >= 0:
                    self.feeds[name] = Tick(feed._by_recv, row, self.prices_ns - feed._recv[row])
            # Not seen_ns: the fill price is an outside price, and an order
            # sent from this call must not rest on a later one.
            self.hedge_fills = run.answers(self.prices_ns)
        self.hedge_pending = {h["id"]: (h["feed"], h["side"], h["sz"]) for h in run.pending}
        self.hedge_position = dict(run.position)

    def __getattr__(self, name):
        if name.startswith("__") or name == "_base":
            raise AttributeError(name)
        return getattr(self._base, name)

    def hedge(self, name: str, side: str, sz: float) -> int:
        if self.seen_ns is None:
            raise ValueError("hedge from on_block: before the first block there is no send time")
        if self._run.live is not self:
            # Sent now, it would leave at that call's time and price.
            raise ValueError("this Context is from an earlier call: hedge with the one on_block was just given")
        if threading.get_ident() != self._run.owner:
            raise ValueError("hedge from the callback thread")
        h = self._run.send(name, side, sz, self._run.seen[self._base.block])
        self.hedge_pending[h["id"]] = (name, side, h["sz"])
        return h["id"]


_HEDGES = {"id": pl.Int64, "feed": pl.String, "side": pl.String, "sz": pl.Float64, "filled": pl.Float64,
           "px": pl.Float64, "fee": pl.Float64, "status": pl.String, "sent_ns": pl.Int64,
           "arrive_ns": pl.Int64, "known_ns": pl.Int64}


class _Run(hyperghost.Strategy):
    """The user's strategy as the simulator sees it: adds the feeds to each
    call and carries the hedges."""

    def __init__(self, strategy, feeds, hedges, block_seen, order_ns, k):
        self.inner, self.feeds, self.venues = strategy, feeds, hedges
        self.block_seen, self.order_ns, self.k = block_seen, order_ns, k
        self.stamps: list[int] = []
        self.seen: list[int] = []
        self.prices: list[int] = []
        self.rows: dict[str, list[int]] = {n: [] for n in feeds}
        self._known = dict.fromkeys(hedges, Fraction(0))
        self._cash = dict.fromkeys(hedges, Fraction(0))
        self.sent: list[dict] = []
        self.pending: list[dict] = []
        self.position = dict.fromkeys(hedges, 0.0)
        self.remaining: dict[tuple, Fraction] = {}
        self.live: Context | None = None
        self.owner = threading.get_ident()
        self.moved = 0
        self._tail_seen = 0

    def add_window(self, replay, *, segmented=False) -> None:
        stamps, seen, tail = _window_clock(replay, self.block_seen, segmented)
        floor = max(self._tail_seen, self.seen[-1] if self.seen else 0)
        self._tail_seen = max(self._tail_seen, tail)
        prices = []
        for i, s in enumerate(seen):
            # A node whose clock is behind the chain's writes a block before
            # its stamp. Nobody had the block then.
            self.moved += s < stamps[i]
            seen[i] = floor = max(floor, s, stamps[i])
            # An order sent now lands k blocks on. Past the end of the window
            # its block is not known yet, only that it is not earlier than
            # the last one here.
            lands = stamps[min(i + self.k, len(stamps) - 1)]
            prices.append(min(floor, lands - self.order_ns))
        self.stamps += stamps
        self.seen += seen
        self.prices += prices
        cut = pl.Series(prices, dtype=pl.Int64)
        for name, feed in self.feeds.items():
            if prices:
                self.rows[name] += [int(i) - 1 for i in feed._recv.search_sorted(cut, side="right")]

    def on_start(self, ctx):
        if hasattr(self.inner, "on_start"):
            self.inner.on_start(Context(ctx, self, None))

    def on_block(self, ctx):
        if hasattr(self.inner, "on_block"):
            self.live = Context(ctx, self, ctx.block)
            try:
                self.inner.on_block(self.live)
            finally:
                self.live = None

    @staticmethod
    def _credit(positions, h):
        size = h["filled"]
        positions[h["feed"]] += size if h["side"] == "buy" else -size

    def answers(self, now: int) -> list[dict]:
        out = [h for h in self.pending if h["known_ns"] <= now]
        if out:
            self.pending = [h for h in self.pending if h["known_ns"] > now]
            for h in out:
                self._credit(self._known, h)
                self.position[h["feed"]] = float(self._known[h["feed"]])
        return [dict(self.sent[h["id"]]) for h in out]

    def send(self, name, side, sz, now) -> dict:
        if name not in self.venues:
            raise ValueError(f"no hedge venue {name!r}: give hedges={{{name!r}: Hedge(...)}} to simulate")
        if side not in ("buy", "sell"):
            raise ValueError("side must be 'buy' or 'sell'")
        sz = float(sz)
        if not (math.isfinite(sz) and sz > 0):
            raise ValueError("a hedge size must be positive")
        v = self.venues[name]
        delay = _ns(v.delay_ms, "Hedge.delay_ms")
        arrive = now + delay
        requested = Fraction(str(sz))
        px, filled, done, written = self._take(name, side, requested, arrive)
        h = {"id": len(self.sent), "feed": name, "side": side, "sz": sz, "filled": float(filled), "px": px,
             "fee": 0.0 if px is None else px * filled * v.fee,
             "status": "no_quote" if px is None else "filled" if filled == requested else "partial" if filled else "missed",
             "sent_ns": now, "arrive_ns": arrive, "known_ns": max(done + delay, written)}
        self.sent.append(h)
        # Keep the exact fill until credited. A partial fill can round up
        # to the requested size in the public float column.
        amount = filled if isinstance(filled, Fraction) else Fraction(str(filled))
        # Cash includes even hedges whose replies arrive after the run.
        # Summing rounded products can give a flat round trip a profit.
        if amount:
            value = amount * Fraction(str(px))
            self._cash[name] += value if side == "sell" else -value
        self.pending.append(dict(h, filled=amount))
        return h

    def _take(self, name, side, sz, arrive):
        """(price or None, size filled, time, written) of a taker order that
        reaches the venue at ``arrive``: the touch, up to the size shown
        there that this run has not taken already. The answer is not known
        before ``written``."""
        feed = self.feeds[name]
        q, times = feed._venue, feed._venue["exch_ns"]
        at = int(times.search_sorted(arrive, side="right")) - 1
        if at < 0 or arrive - times[at] > _ns(self.venues[name].max_quote_age_ms, "max_quote_age_ms"):
            return None, 0.0, arrive, 0
        rows, done = [at], arrive
        if feed._discrete and times[at] != arrive:
            if at + 1 == len(times):
                return None, 0.0, arrive, 0
            rows.append(at + 1)
            done = times[at + 1]
        # On Hyperliquid the answer carries the book after a block, and a
        # block's stamp is not when anyone has the block: the node wrote it
        # later.
        written = q["recv_ns"][rows[-1]] if feed._discrete else 0
        col = "ask" if side == "buy" else "bid"
        pxs = [q[col][r] for r in rows]
        if None in pxs:
            return None, 0.0, done, written
        px = max(pxs) if side == "buy" else min(pxs)
        if f"{col}_sz" in q.columns:
            # A between-block fill depends on both quotes. Limit it by
            # each one's remaining size and charge the same fill to both.
            # Decimal orders must exhaust a decimal quote exactly. Subtracting
            # binary floats can leave a phantom fill or short the last order.
            keys = [(name, side, r) for r in rows]
            for key, r in zip(keys, rows):
                if key not in self.remaining:
                    shown = q[f"{col}_sz"][r] or 0.0
                    self.remaining[key] = Fraction(str(shown))
                sz = min(sz, self.remaining[key])
            for key in keys:
                self.remaining[key] -= sz
        return px, sz, done, written

    def results(self):
        """(frame, PnL per venue), every hedge included."""
        frame = pl.DataFrame(self.sent, schema=_HEDGES)
        # Include outstanding replies without exposing them to the strategy.
        positions = self._known.copy()
        for h in self.pending:
            self._credit(positions, h)
        pnl = {}
        for name, v in self.venues.items():
            mine = [h for h in self.sent if h["feed"] == name]
            pos = float(positions[name])
            cash = float(self._cash[name])
            fees = math.fsum(h["fee"] for h in mine)
            mark = None
            if self.seen:
                end = max([self.seen[-1]] + [h["known_ns"] for h in mine])
                q = self.feeds[name]._venue
                at = int(q["exch_ns"].search_sorted(end, side="right")) - 1
                if at >= 0 and end - q["exch_ns"][at] <= _ns(v.max_quote_age_ms, "max_quote_age_ms"):
                    b, a = q["bid"][at], q["ask"][at]
                    if b is not None and a is not None:
                        mark = (Fraction(str(b)) + Fraction(str(a))) / 2
            # Value inventory on the same decimal basis as executions.
            # Round once after combining the two legs of gross PnL.
            inv = Fraction(0) if not positions[name] else None if mark is None else positions[name] * mark
            gross = None if inv is None else float(self._cash[name] + inv)
            pnl[name] = {"position": pos, "cash": cash, "mark": None if mark is None else float(mark),
                         "inventory": None if inv is None else float(inv),
                         "gross": gross, "fees": fees, "net": None if gross is None else gross - fees,
                         "notional": math.fsum(h["filled"] * h["px"] for h in mine if h["px"] is not None),
                         "hedges": len(mine), "unfilled": sum(h["status"] != "filled" for h in mine)}
        return frame, pnl


def simulate(replay, strategy, feeds: dict[str, Feed], *, hedges: dict[str, Hedge] | None = None,
             block_seen: str | float = "node", order_ms: float = 0.0, **options) -> hyperghost.Simulation:
    """Run ``strategy`` on ``replay`` with outside prices and hedges.

    ``replay`` is a ``NodeReplay``, an ``OxfordReplay``, or consecutive node
    windows as :func:`hyperghost.simulate_segments` takes them. ``options``
    are those of ``simulate`` (``latency``, fees, ``impact``...). The
    strategy is an ordinary :class:`hyperghost.Strategy` whose ``ctx`` is a
    :class:`Context`; one that ignores the additions gets the result plain
    ``simulate`` gives.

    ``block_seen`` says when the strategy has a block: ``"node"``, when the
    node that recorded it had written it (its ``local_time``), or a delay in
    ms after the block's stamp. The stamp itself is too early: the node in
    the bundled SOL recording wrote a block a median 245 ms after it.

    At each block the strategy gets the last message of each feed received
    by then, but none received later than ``order_ms`` before the stamp of
    the block its orders land in (``latency`` blocks on, or the shortest
    delay that :class:`hyperghost.Delays` can draw). Without that cap a
    ``latency`` shorter than the node's delay would let an order trade on a
    price that arrived after it. ``assumptions["outside"]["blocks_capped"]``
    counts the blocks where it applied: if that is most of them, ``latency``
    is too short for this node (``docs/order-latency.md``).

    The result is a :class:`hyperghost.Simulation` (``pnl`` is the
    Hyperliquid leg alone) with three more fields: ``hedges``, a frame with
    one row per hedge; ``hedge_pnl``, venue name to ``position``, ``cash``,
    ``mark``, ``inventory``, ``gross``, ``fees``, ``net``, ``notional``,
    ``hedges`` and ``unfilled``; and ``total``, both legs together:
    ``position``, ``gross``, ``fees`` and ``net``. A hedge sent just before
    the end counts even if its answer came after it.
    """
    hedges = dict(hedges or {})
    feeds = dict(feeds)
    for name, f in feeds.items():
        if not isinstance(f, Feed):
            raise TypeError(f"feed {name!r} must be an outside.Feed")
    for name, h in hedges.items():
        if name not in feeds:
            raise ValueError(f"hedge venue {name!r} has no feed")
        if not isinstance(h, Hedge):
            raise TypeError(f"hedges[{name!r}] must be an outside.Hedge")
        if feeds[name]._venue is None:
            raise ValueError(f"to hedge on {name!r} its feed needs exch_ns, bid and ask")
    # The soonest block an order can land in: exact for a plain block count,
    # the shortest delay that can be drawn for Delays, and the next block if
    # takers pay for a head start.
    latency, delays = _split_latency(options.get("latency", 1))
    if delays is not None:
        latency = min(delays.quantile(a, 0) for a in ACTIONS)
    try:
        latency = operator.index(latency)    # a NumPy integer is a block count too
    except TypeError:
        latency = 1                          # not a count: the simulator refuses it
    if options.get("taker_rate_bps"):
        latency = 1
    run = _Run(strategy, feeds, hedges, block_seen, _ns(order_ms, "order_ms"), max(latency, 1))
    if hasattr(replay, "simulate"):
        run.add_window(replay)
        sim = replay.simulate(run, **options)
    elif isinstance(replay, Iterable):
        def windows():
            for r in replay:
                run.add_window(r, segmented=True)
                yield r

        sim = hyperghost.simulate_segments(windows(), run, **options)
    else:
        raise TypeError("replay must be a NodeReplay, an OxfordReplay or consecutive NodeReplay windows")
    for name, rows in run.rows.items():
        if rows and max(rows) < 0:
            raise ValueError(f"feed {name!r} has no message received during the replay: check that both "
                             "cover the same time")

    sim.hedges, sim.hedge_pnl = run.results()
    legs = [sim.pnl, *sim.hedge_pnl.values()]
    add = lambda k: None if any(p[k] is None for p in legs) else math.fsum(p[k] for p in legs)
    sim.total = {k: add(k) for k in ("position", "gross", "fees", "net")}

    lag = sorted(s - t for s, t in zip(run.seen, run.stamps))
    n = len(lag)
    a = sim.assumptions
    a["strategy"] = type(strategy).__name__
    a["outside"] = {
        "block_seen": block_seen if block_seen == "node" else float(block_seen),
        "block_seen_p50_ms": lag[n // 2] / _MS if n else None,
        "last_seen_ns": run.seen[-1] if run.seen else None,
        "order_ms": float(order_ms),
        "blocks_capped": sum(p < s for p, s in zip(run.prices, run.seen)),
        "blocks_moved": run.moved,
        "feeds": {name: {
            "messages": f._by_recv.height,
            "delay_p50_ms": f.delay_p50_ms,
            "moved_rows": f.moved_rows,
            "moved_max_ms": f.moved_max_ms,
            "blocks_without_price": sum(r < 0 for r in run.rows[name]),
            "longest_silence_ms": max(
                ((p - f._recv[r]) / _MS for p, r in zip(run.prices, run.rows[name]) if r >= 0), default=None),
        } for name, f in feeds.items()},
        "hedges": {name: {**asdict(h), "sizes_known": {"bid_sz", "ask_sz"} <= set(feeds[name]._venue.columns),
                          "hyperliquid": feeds[name]._discrete} for name, h in hedges.items()},
    }
    sim.caveats = hyperghost.caveats.caveats(a)
    return sim
