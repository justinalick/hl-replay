"""Replay one shared gateway with rolling request budgets. All times are ms."""

from __future__ import annotations

import heapq
from collections import deque
from dataclasses import dataclass
from itertools import count


def _clients(values):
    if isinstance(values, (str, bytes)):
        raise ValueError("expected a collection of client names")
    return tuple(values)


@dataclass(frozen=True)
class Budget:
    version: str
    weight: int = 1200
    cancel_reserve: int = 0
    inflight: int = 100
    window: int = 60000

    def __post_init__(self):
        if (
            not self.version
            or any(
                type(i) is not int or i <= 0
                for i in (self.weight, self.inflight, self.window)
            )
            or type(self.cancel_reserve) is not int
            or not 0 <= self.cancel_reserve < self.weight
        ):
            raise ValueError("invalid gateway budget")


@dataclass(frozen=True)
class Account:
    limit: int = 10000
    used: int = 0
    capacity: int = 1000
    resting: tuple[str, ...] = ()

    def __post_init__(self):
        object.__setattr__(self, "resting", _clients(self.resting))


@dataclass(frozen=True)
class Batch:
    at: int
    strategy: str
    account: str
    action: str
    clients: tuple[str, ...]
    latency: int
    payload_error: bool = False
    errors: tuple[str, ...] = ()
    restricted: tuple[str, ...] = ()  # reduce-only or trigger

    def __post_init__(self):
        # Adapters may reuse their buffers before the replay sorts arrivals.
        for name in ("clients", "errors", "restricted"):
            object.__setattr__(self, name, _clients(getattr(self, name)))


@dataclass(frozen=True)
class Result:
    batch: Batch
    sent: int | None
    reply: int | None
    status: str
    outcomes: tuple
    weight: int
    units: int

    @property
    def delay(self):
        return None if self.sent is None else self.sent - self.batch.at


def simulate(budget: Budget, accounts, batches, until):
    """Bounded replay. Replies release capacity. Cancels queued together go first."""
    if type(until) is not int or until < 0:
        raise ValueError("invalid horizon")
    opened = {}
    used = {}
    for name, a in accounts.items():
        if (
            not name
            or any(type(x) is not int or x < 0 for x in (a.limit, a.used, a.capacity))
            or len(set(a.resting)) != len(a.resting)
        ):
            raise ValueError("bad account")
        opened[name] = set(a.resting)
        used[name] = a.used
    todo = list(batches)
    for b in todo:
        if (
            not b.clients
            or any(not c for c in b.clients)
            or not b.strategy
            or b.account not in accounts
            or type(b.at) is not int
            or not 0 <= b.at <= until
            or type(b.latency) is not int
            or b.latency < 0
            or b.action not in ("order", "cancel")
            or len(set(b.clients)) != len(b.clients)
            or not set(b.errors + b.restricted) <= set(b.clients)
        ):
            raise ValueError("invalid batch")
    arrivals = deque(sorted(enumerate(todo), key=lambda pair: pair[1].at))
    replies = []
    dispatch = count()
    waiting = []
    spend = deque()
    weight = 0
    results = [None] * len(todo)
    stale = {}
    withdrawn = []
    now = 0
    while True:
        while spend and spend[0][0] <= now:
            weight -= spend.popleft()[1]
        while replies and replies[0][0] <= now:
            _, _, i = heapq.heappop(replies)
            b = todo[i]
            live = opened[b.account]
            outcomes = []
            if not b.payload_error:
                # Index these flags once per reply. Scanning the captured
                # tuples for every client is quadratic on mixed batches.
                errors = set(b.errors) if b.errors else ()
                restricted = set(b.restricted) if b.restricted else ()
                for c in b.clients:
                    key = (b.account, c)
                    if c in errors:
                        status = "rejected"
                    elif b.action == "cancel":
                        if c in live:
                            live.remove(c)
                            status = "canceled"
                            if key in stale:
                                withdrawn.append((key, now - stale.pop(key)))
                        else:
                            status = "not_open"
                    elif c in live:
                        status = "duplicate"
                    elif len(live) >= accounts[b.account].capacity or (
                        len(live) >= 1000 and c in restricted
                    ):
                        status = "open_limit"
                    else:
                        live.add(c)
                        status = "open"
                    outcomes.append((c, status))
            old = results[i]
            results[i] = Result(
                b,
                old.sent,
                now,
                "payload_error" if b.payload_error else "answered",
                tuple(outcomes),
                old.weight,
                old.units,
            )
        while arrivals and arrivals[0][1].at == now:
            i, b = arrivals.popleft()
            if b.action == "cancel":
                for c in b.clients:
                    if c in opened[b.account]:
                        stale.setdefault((b.account, c), now)
            heapq.heappush(waiting, (b.action != "cancel", b.at, i))
        while waiting:
            order, _, i = waiting[0]
            b = todo[i]
            cost = 1 + len(b.clients) // 40
            size = len(b.clients)
            capacity = budget.weight - (budget.cancel_reserve if order else 0)
            limit = accounts[b.account].limit
            if not order:
                limit = min(2 * limit, limit + 100000)
            if cost > capacity or used[b.account] + size > limit:
                status = "overweight" if cost > capacity else "account_limit"
                results[i] = Result(b, None, None, status, (), 0, 0)
                heapq.heappop(waiting)
                continue
            if weight + cost > capacity or len(replies) >= budget.inflight:
                break
            heapq.heappop(waiting)
            used[b.account] += size
            weight += cost
            spend.append((now + budget.window, cost))
            # Batch indices put results back in caller order. A tie at
            # reply time follows the gateway's actual dispatch order.
            heapq.heappush(replies, (now + b.latency, next(dispatch), i))
            results[i] = Result(b, now, None, "inflight", (), cost, size)
            if not b.latency:
                break
        times = []
        if arrivals:
            times.append(arrivals[0][1].at)
        if replies:
            times.append(replies[0][0])
        if waiting and spend:
            times.append(spend[0][0])
        if not times or min(times) > until:
            break
        now = min(times)
    for _, _, i in waiting:
        results[i] = Result(todo[i], None, None, "queued", (), 0, 0)
    return {
        "version": budget.version,
        "results": results,
        "used": used,
        "open": opened,
        "withdrawals_ms": withdrawn,
        "unresolved_ms": {k: until - t for k, t in stale.items()},
        "weight_sent": sum(r.weight for r in results),
    }
