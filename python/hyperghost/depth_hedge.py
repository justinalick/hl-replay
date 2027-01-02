"""Shared simulated IOC liquidity for event_replay. Prices per common base unit."""

from __future__ import annotations

from dataclasses import dataclass
from decimal import MAX_PREC, Context, Decimal

from .event_replay import Event


def _fee(millionths):
    # Construct directly at the ppm scale. Division can round or trap
    # after the exchange has already consumed the price level.
    return Decimal(f"{millionths}e-6")


def _number(x, minimum=0):
    if type(x) is not int or x < minimum:
        raise ValueError("invalid integer units")
    return x


@dataclass(frozen=True)
class Venue:
    lot: int
    fee_ppm: int
    delay_ns: int
    reply_ns: int
    ttl_ns: int

    def __post_init__(self):
        for v in (self.delay_ns, self.reply_ns, self.ttl_ns):
            _number(v)
        _number(self.lot, 1)
        _number(self.fee_ppm, -1000000)


@dataclass(frozen=True)
class Depth:
    """Price -> displayed contracts. Full snapshots on each represented side."""

    bids: dict
    asks: dict
    complete: bool = True

    def __post_init__(self):
        if type(self.complete) is not bool:
            raise ValueError("complete must be a boolean")
        # Capture adapters may refill their level buffers before the tape
        # runs. Both arrival and receipt must retain this exact observation.
        object.__setattr__(self, "bids", dict(self.bids))
        object.__setattr__(self, "asks", dict(self.asks))
        for side in (self.bids, self.asks):
            for price, count in side.items():
                _number(price, 1)
                _number(count, 1)
        if self.bids and self.asks and max(self.bids) >= min(self.asks):
            raise ValueError("crossed snapshot")

    def _snapshot(self):
        # Construction already validated the integer keys and sizes.
        # Copy those maps without another Python scan of every level.
        result = object.__new__(Depth)
        object.__setattr__(result, "bids", self.bids.copy())
        object.__setattr__(result, "asks", self.asks.copy())
        object.__setattr__(result, "complete", self.complete)
        return result

    def events(self, name, exch_ns, recv_ns):
        # Direct exchange drivers can reserve liquidity on the received
        # tick while an IOC is in flight. Isolate the private price maps
        # even when event_replay.run is not copying the event stream.
        private = self._snapshot()
        # The same observation can be published again at a later time.
        received = self._snapshot()
        return (
            Event("depth", name, exch_ns, private, exch_ns),
            Event("tick", name, recv_ns, received, exch_ns),
        )


@dataclass(frozen=True)
class Request:
    client: str
    units: int
    limit: int
    benchmark: int
    sent_ns: int
    reply_ns: int
    rejected: bool = False

    def __post_init__(self):
        if not self.client or type(self.units) is not int or not self.units:
            raise ValueError("invalid hedge")
        _number(self.limit, 1)
        _number(self.benchmark, 1)
        _number(self.sent_ns)
        _number(self.reply_ns)


@dataclass(frozen=True)
class Execution:
    client: str
    venue: str
    at: int
    units: int
    price: int
    fee: Decimal
    slippage: int


@dataclass(frozen=True)
class Reply:
    request: Request
    status: str
    remaining: int
    fills: tuple[Execution, ...]
    limited_depth: bool


def route(client, now, units, limit, benchmark, venues, ticks, *, episode=None):
    """Allocate from received snapshots only. Return arrivals and unroutable units."""
    _number(now)
    _number(limit, 1)
    _number(benchmark, 1)
    if type(units) is not int or units == 0 or not client:
        raise ValueError("need a signed hedge and unique client prefix")
    if episode is not None and (
        episode.hedge is None
        or episode.hedge_ack is None
        or episode.hedge_status not in ("ok", "rejected")
    ):
        raise ValueError("unresolved hedge scenario")
    sign = 1 if units > 0 else -1
    levels = []
    for name, event in ticks.items():
        v = venues[name]
        if (
            event.kind != "tick"
            or event.venue != name
            or event.exch_ns is None
            or event.recv_ns > now
        ):
            raise ValueError("need delivered depth ticks")
        if now - event.exch_ns > v.ttl_ns:
            continue
        book = event.data
        cost = sign * 1000000 + v.fee_ppm
        for px, size in (book.asks if sign > 0 else book.bids).items():
            if (px - limit) * sign <= 0:
                levels.append((px * cost, name, px, size))
    allocation = {}
    left = abs(units)
    levels.sort()
    for _, name, _, size in levels:
        lot = venues[name].lot
        take = min(size, left // lot) * lot
        if take:
            allocation[name] = allocation.get(name, 0) + take
            left -= take
            if not left:
                break
    orders = []
    for name, size in allocation.items():
        v = venues[name]
        at = now + (episode.hedge if episode is not None else v.delay_ns)
        order = Request(
            client,
            sign * size,
            limit,
            benchmark,
            now,
            episode.hedge_ack if episode is not None else v.reply_ns,
            episode is not None and episode.hedge_status == "rejected",
        )
        orders.append(Event("arrival", name, at, order, at))
    return orders, sign * left


class Exchange:
    """Private venue state. Use a new instance for each independent replay."""

    def __init__(self, venues):
        self.venues = dict(venues)
        self._books = {}
        self._left = {}
        self._ids = set()
        self.executions = []
        self.replies = []
        self._last = 0

    def __call__(self, event):
        name = event.venue
        v = self.venues[name]
        now = event.recv_ns
        if now < self._last:
            raise ValueError("exchange clock reversal")
        self._last = now
        if event.kind == "depth":
            q = event.data
            for side in ("bids", "asks"):
                available = self._left.get((name, side), {})
                # Only positive changes replenish consumed depth. A decrease
                # removes available size first. Missing truncated levels retain
                # their depletion until a full snapshot clears them.
                # Untouched levels always have their full displayed size.
                # Update truncated snapshots in place to avoid copying history.
                new = {} if q.complete else available
                if available:
                    for price, size in getattr(q, side).items():
                        if price in available:
                            prior, unused = available[price]
                            new[price] = (size, max(0, unused + size - prior))
                self._left[name, side] = new
            self._books[name] = event
            return ()
        if event.kind != "arrival":
            raise ValueError("expected private event")
        r = event.data
        key = name, r.client
        if key in self._ids or r.sent_ns > now or r.units % v.lot:
            raise ValueError("duplicate, early or off-lot hedge")
        self._ids.add(key)
        snapshot = self._books.get(name)
        fills = []
        left = r.units
        if r.rejected:
            status = "rejected"
        elif snapshot is None or now - snapshot.exch_ns > v.ttl_ns:
            status = "stale"
        else:
            sign = 1 if left > 0 else -1
            side = "asks" if left > 0 else "bids"
            available = self._left[name, side]
            levels = getattr(snapshot.data, side)
            for px in sorted(levels, reverse=sign < 0):
                if not left or sign * (px - r.limit) > 0:
                    break
                shown = levels[px]
                _, unused = available.get(px, (shown, shown))
                take = min(abs(left) // v.lot, unused)
                if not take:
                    continue
                available[px] = (shown, unused - take)
                units = sign * take * v.lot
                left -= units
                fee = _fee(abs(units) * px * v.fee_ppm)
                fills.append(
                    Execution(
                        r.client, name, now, units, px, fee, units * (px - r.benchmark)
                    )
                )
            status = "filled" if not left else "partial" if fills else "missed"
        reply = Reply(
            r,
            status,
            left,
            tuple(fills),
            snapshot is None or not snapshot.data.complete,
        )
        self.executions.extend(fills)
        ack = Event("ack", name, now + r.reply_ns, reply, now)
        self.replies.append(ack)
        return (ack,)


def exposure(primary, replies, until_ns):
    """Reconcile signed primary fills with execution and acknowledgment timelines."""
    _number(until_ns)
    changes = []
    for t, units in primary:
        _number(t)
        if type(units) is not int:
            raise ValueError("expected signed units")
        changes.append((t, 0, units, units))
    fees = Decimal(0)
    exact = Context(prec=MAX_PREC)
    slippage = 0
    for ack in replies:
        if ack.exch_ns <= until_ns:
            for f in ack.data.fills:
                changes.append((f.at, 1, f.units, 0))
                changes.append((ack.recv_ns, 2, 0, f.units))
                fees = exact.add(fees, f.fee)
                slippage += f.slippage
    actual = known = peak = peak_known = area = last = 0
    timeline = []
    for t, _, delta, seen in sorted(changes, key=lambda x: x[:2]):
        if t > until_ns:
            break
        area += abs(actual) * (t - last)
        last = t
        actual += delta
        known += seen
        peak = max(peak, abs(actual))
        peak_known = max(peak_known, abs(known))
        timeline.append((t, actual, known))
    return {
        "timeline": timeline,
        "residual": actual,
        "confirmed": known,
        "peak": peak,
        "peak_confirmed": peak_known,
        "unit_ns": area + abs(actual) * (until_ns - last),
        "fees": fees,
        "slippage": slippage,
    }
