"""Voluntary exit stress on explicitly external depth, with censored exits."""

from __future__ import annotations

from dataclasses import dataclass, replace
from decimal import MAX_PREC, Context, Decimal
from fractions import Fraction
from math import ceil

from .depth_hedge import Depth, Exchange, route
from .event_replay import Event, run


@dataclass(frozen=True)
class Snapshot:
    venue: str
    exch_ns: int
    recv_ns: int
    public: Depth
    own: Depth
    survival_ppm: int = 1000000

    def events(self):
        """Remove private resting contracts before applying survival haircuts."""
        if (
            type(self.survival_ppm) is not int
            or not 0 <= self.survival_ppm <= 1000000
            or not self.own.complete
        ):
            raise ValueError("require measured survival and complete ownership")

        def external(all_sizes, desk):
            if any(n > all_sizes.get(px, 0) for px, n in desk.items()):
                raise ValueError("ownership exceeds public depth")
            result = {}
            for px, n in all_sizes.items():
                lots = (n - desk.get(px, 0)) * self.survival_ppm // 1000000
                if lots:
                    result[px] = lots
            return result

        return Depth(
            external(self.public.bids, self.own.bids),
            external(self.public.asks, self.own.asks),
            self.public.complete,
        ).events(self.venue, self.exch_ns, self.recv_ns)


@dataclass(frozen=True)
class Exit:
    start_units: int
    deadline_ns: int
    residual: int
    confirmed: int
    filled: int
    slippage: int
    fees: Decimal
    unit_ns: int
    flat_ns: int | None
    limited_depth: bool

    @property
    def cost(self):
        return Context(prec=MAX_PREC).add(self.slippage, self.fees)


def stress(
    position,
    venues,
    snapshots,
    *,
    start_ns,
    deadlines,
    benchmark,
    limit,
    retries=(),
    offline=(),
    extra_delay_ns=0,
):
    """One path, multiple elapsed deadlines. Retry offsets and common delay are ns."""
    times = tuple(deadlines)
    retries = tuple(retries)
    offline = {offline} if isinstance(offline, str) else set(offline)
    if (
        type(position) is not int
        or not position
        or not times
        or any(
            type(n) is not int or n < 0
            for n in (start_ns, extra_delay_ns, *times, *retries)
        )
        or any(type(n) is not int or n <= 0 for n in (benchmark, limit))
        or not offline <= venues.keys()
    ):
        raise ValueError("invalid unwind scenario")
    active = {
        name: replace(
            v,
            delay_ns=v.delay_ns + extra_delay_ns,
            reply_ns=v.reply_ns + extra_delay_ns,
        )
        for name, v in venues.items()
        if name not in offline
    }
    tape = []
    for s in snapshots:
        if s.venue not in venues:
            raise ValueError("unknown venue")
        if s.venue in active:
            tape.extend(s.events())
    tape.extend(Event("timer", "desk", start_ns + t) for t in sorted({0, *retries}))
    exchange = Exchange(active)

    class Liquidator:
        def __init__(self):
            self.ticks = {}
            self.reserved = 0
            self.known = position
            self.sequence = 0

        def on_tick(self, tick):
            previous = self.ticks.get(tick.venue)
            if previous is None or previous.exch_ns <= tick.exch_ns:
                self.ticks[tick.venue] = tick

        def on_ack(self, event):
            reply = event.data
            self.reserved -= reply.request.units
            self.known += reply.request.units - reply.remaining

        def on_timer(self, event):
            need = -self.known - self.reserved
            if not need:
                return
            self.sequence += 1
            orders, _ = route(
                str(self.sequence),
                event.recv_ns,
                need,
                limit,
                benchmark,
                active,
                self.ticks,
            )
            self.reserved += sum(o.data.units for o in orders)
            return orders

    run(tape, Liquidator(), exchange=exchange, until_ns=start_ns + max(times))
    # The exchange emits executions in time order, but a slower reply
    # can be overtaken by a later trade at another venue. Walk the two
    # clocks independently, including all events at each deadline.
    first_limited = min(
        (e.recv_ns for e in tape if e.kind == "depth" and not e.data.complete),
        default=None,
    )
    fills = iter(exchange.executions)
    replies = iter(sorted(exchange.replies, key=lambda e: e.recv_ns))
    fill = next(fills, None)
    ack = next(replies, None)
    remaining = confirmed = position
    last = start_ns
    fees = Decimal(0)
    exact = Context(prec=MAX_PREC)
    area = slippage = 0
    flat = None
    reports = {}
    for deadline in sorted(set(times)):
        end = start_ns + deadline
        while fill is not None and fill.at <= end:
            area += abs(remaining) * (fill.at - last)
            last = fill.at
            remaining += fill.units
            slippage += fill.slippage
            fees = exact.add(fees, fill.fee)
            if not remaining and flat is None:
                flat = last - start_ns
            fill = next(fills, None)
        while ack is not None and ack.recv_ns <= end:
            confirmed += ack.data.request.units - ack.data.remaining
            ack = next(replies, None)
        reports[deadline] = Exit(
            position,
            deadline,
            remaining,
            confirmed,
            abs(position) - abs(remaining),
            slippage,
            fees,
            area + abs(remaining) * (end - last),
            flat,
            first_limited is not None and first_limited <= end,
        )
    return [reports[t] for t in times]


def tails(observations, *, quantile=0.95, minimum=100):
    """Pool independent episode IDs by signed size and deadline. Never impute residuals."""
    if not 0 < quantile < 1 or type(minimum) is not int or minimum < 2:
        raise ValueError("invalid tail settings")
    groups = {}
    for day, row in observations:
        group = groups.setdefault((row.start_units, row.deadline_ns), {})
        if day in group:
            raise ValueError("repeated independent observation")
        group[day] = row
    result = {}
    for key, group in groups.items():
        costs = sorted(r.cost for r in group.values() if r.flat_ns is not None)
        n = len(costs)
        rank = ceil(Fraction(str(quantile)) * n)
        result[key] = {
            "completed": n,
            "censored": len(group) - n,
            "residual_units": sum(abs(r.residual) for r in group.values()),
            "completed_cost_quantile": costs[rank - 1]
            if n >= minimum and n - rank >= 1
            else None,
        }
    return result
