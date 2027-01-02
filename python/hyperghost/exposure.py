"""Shadow position reservations per account and market. No order transmission."""

from dataclasses import dataclass
from itertools import chain
from threading import Lock

from ._hyperghost import lot_bounds
from .account import Order, Reconciliation, _integer


@dataclass(frozen=True)
class Exposure:
    confirmed: int
    minimum: int
    maximum: int
    gross_working: int
    by_strategy: dict


def bounds(position, orders):
    """Include every live leaf, even if its cancellation has been submitted."""
    leaves = {}
    for order in orders:
        if order.remaining:
            leaves.setdefault(order.strategy, []).append(order.remaining)
    low, high, gross = lot_bounds(
        position, [x for group in leaves.values() for x in group]
    )
    return Exposure(
        position,
        low,
        high,
        gross,
        {s: lot_bounds(0, sizes) for s, sizes in leaves.items()},
    )


class ShadowLimits:
    """Use a single shared instance for all strategies in this scope."""

    def __init__(self, account, market, absolute, gross):
        if min(_integer(absolute), _integer(gross)) <= 0:
            raise ValueError("limits must be positive")
        self._scope = account, market
        self._absolute = absolute
        self._gross = gross
        self._lock = Lock()
        self._pending = {}
        self._working = {}
        self._disputed_orders = {}
        self._terminal_ids = {}
        self._unbound_sides = {}
        self._disputed_fills = set()
        self._known = set()
        self._reserved_lots = {}
        self._pending_caps = {}
        self._cut = -1
        self._accepted = -1
        self._clear_cut()

    def _clear_cut(self):
        self._current = None
        self._totals = None

    def invalidate(self):
        """Block new reservations on a feed gap, expiry or unprocessed event."""
        with self._lock:
            self._clear_cut()

    def _remember_cap(self, order, executed):
        cap = abs(order.remaining) + executed
        previous = self._pending_caps.get(order.client, cap)
        self._pending_caps[order.client] = min(previous, cap)

    def _remember_dispute(self, report):
        view = report.observed
        # A disputed cut can reveal risk but cannot retire it. Keep
        # one example per identity even across many partial fills.
        remote = getattr(report, "disputed_orders", ())
        # An unbound pending instruction has no associated executions.
        # For a bound one only use an explicit same-source execution total.
        for _, order, executed in getattr(report, "disputed_pending", ()):
            self._remember_cap(order, executed)
        for o in chain(view.orders, remote):
            if o.oid is None and o.remaining:
                self._remember_cap(o, 0)
            self._known.add(o.client)
            if o.remaining:
                identity = o.client, o.oid, o.strategy, o.remaining > 0
                self._disputed_orders[identity] = o
            elif o.oid is not None:
                # A compacted terminal row may disappear, but its client
                # cannot subsequently resolve to another venue order.
                self._terminal_ids.setdefault(o.client, set()).add(o.oid)
        self._disputed_fills.update(view.fills)
        self._disputed_fills.update(getattr(report, "disputed_fills", ()))

    def _validate(self, view):
        if self._disputed_fills and not self._disputed_fills.issubset(view.fills):
            raise ValueError("disputed execution disappeared or changed")
        # Terminal leaves have no sign. Compare each execution rather than
        # netting trades, even when the venue ID was learned at completion.
        sides = {(f.oid, f.lots > 0) for f in view.fills}
        indexed = {o.client: o for o in view.orders}
        unbound = []
        for old in chain(self._working.values(), self._disputed_orders.values()):
            new = indexed.get(old.client)
            if (
                new is None
                or new.strategy != old.strategy
                or (old.oid is not None and old.oid != new.oid)
                or old.remaining * new.remaining < 0
                or (new.oid, old.remaining < 0) in sides
            ):
                raise ValueError("working order disappeared or changed identity")
            # A cancel can clear leaves before a venue ID arrives.
            # DropCopy may never have seen the disputed direction.
            if new.oid is None and new.state == "canceled":
                unbound.append((old.client, old.remaining > 0))
        for client in indexed.keys() & self._unbound_sides.keys():
            for positive in self._unbound_sides[client]:
                if (indexed[client].oid, not positive) in sides:
                    raise ValueError("unbound order execution identity conflict")
        # A compacted terminal row still owns its venue ID. The local
        # journal need never have seen the disputed client.
        owners = {}
        for client, ids in self._terminal_ids.items():
            current = indexed.get(client)
            if len(ids) != 1 or (current and current.oid not in ids):
                raise ValueError("disputed terminal venue identity conflict")
            oid = next(iter(ids))
            if owners.setdefault(oid, client) != client:
                raise ValueError("disputed terminal venue identity conflict")
        if owners:
            for order in view.orders:
                if owners.get(order.oid, order.client) != order.client:
                    raise ValueError("disputed terminal venue identity conflict")
        for key, intent in self._pending.items():
            if key in indexed:
                order = indexed[key]
                if (
                    order.strategy != intent.strategy
                    or order.remaining * intent.remaining < 0
                    or (order.oid, intent.remaining < 0) in sides
                ):
                    raise ValueError("reservation identity conflict")
        # The journal may never have seen the original reservation. Charge
        # cumulative executions and live leaves against it even after ack.
        if self._reserved_lots or self._pending_caps:
            available = {}
            for order in view.orders:
                limit = self._reserved_lots.get(order.client)
                cap = self._pending_caps.get(order.client)
                if limit is not None:
                    if order.remaining * limit < 0 or (order.oid, limit < 0) in sides:
                        raise ValueError("reservation identity conflict")
                    cap = abs(limit) if cap is None else min(cap, abs(limit))
                if cap is None:
                    continue
                left = cap - abs(order.remaining)
                if left < 0:
                    raise ValueError("order exceeds reservation")
                if order.oid is not None:
                    available[order.oid] = left
            for fill in view.fills:
                if fill.oid in available:
                    available[fill.oid] -= abs(fill.lots)
                    if available[fill.oid] < 0:
                        raise ValueError("execution exceeds reservation")
        return indexed, unbound

    def refresh(self, report: Reconciliation):
        """Consume strictly advancing snapshots. Never release by absence."""
        with self._lock:
            self._clear_cut()
            view = report.observed
            if (view.account, view.market) != self._scope:
                raise ValueError("wrong scope or stale watermark")
            if view.cut <= self._cut:
                # Failed reports advance the high watermark, but cannot
                # supersede evidence since the last accepted snapshot.
                if view.cut >= self._accepted:
                    self._remember_dispute(report)
                raise ValueError("wrong scope or stale watermark")
            self._cut = view.cut
            if not report.ready:
                self._remember_dispute(report)
                return
            try:
                indexed, unbound = self._validate(view)
            except ValueError:
                # A cut may agree across all sources but still contradict
                # our own history. Its new orders and fills count as evidence.
                self._remember_dispute(report)
                raise
            self._pending = {k: v for k, v in self._pending.items() if k not in indexed}
            for client, positive in unbound:
                self._unbound_sides.setdefault(client, set()).add(positive)
            self._working = {k: o for k, o in indexed.items() if o.remaining}
            # Never recycle a client ID, even if a later cut omits terminal
            # history. Invalidation only retires the exposure measurement.
            self._known.update(indexed)
            self._disputed_orders.clear()
            self._disputed_fills.clear()
            self._accepted = view.cut
            self._current = view

    def _measure(self):
        if self._current is None:
            raise RuntimeError("unknown exposure")
        return bounds(
            self._current.position,
            chain(self._working.values(), self._pending.values()),
        )

    def exposure(self):
        with self._lock:
            return self._measure()

    def reserve(self, client, strategy, lots, *, cut):
        """Atomically check and reserve. Caller must retire stale cuts."""
        _integer(cut)  # A rounded watermark can compare equal to a later cut.
        intent = Order(client, None, strategy, lots, "pending")
        with self._lock:
            if self._current is None or cut != self._cut:
                raise RuntimeError("unknown exposure")
            if client in self._pending or client in self._known:
                raise ValueError("duplicate client id")
            if self._totals is None:
                # Compute the cut once, without constructing the per-strategy
                # report. Preserve lot_bounds' signed input checks.
                leaves = chain(self._working.values(), self._pending.values())
                self._totals = lot_bounds(
                    self._current.position, [o.remaining for o in leaves]
                )
            low, high, gross = self._totals
            dl, dh, dg = lot_bounds(0, [lots])
            low, high, gross = low + dl, high + dh, gross + dg
            # An order can only move its own side of the interval. Checking the
            # other side would refuse the sale that brings a long back in limit.
            breach = high > self._absolute if lots > 0 else low < -self._absolute
            if breach or gross > self._gross:
                return False
            self._reserved_lots[client] = lots
            self._pending[client] = intent
            self._totals = low, high, gross
            return True
