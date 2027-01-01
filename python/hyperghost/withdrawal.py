"""Read-only audit of a single external quote-inhibit episode."""

from __future__ import annotations

from dataclasses import dataclass
from itertools import chain

from .account import Reconciliation, _PENDING_STATES, _executions, _integer, _key


@dataclass(frozen=True)
class Withdrawal:
    elapsed_ns: int
    acknowledged_ns: int | None
    submitted_ns: dict
    dispositions: dict
    unresolved: tuple
    working_lots: int | None
    post_inhibit_fills: tuple
    post_inhibit_orders: tuple
    position: int | None
    cleared_ns: int | None
    scheduled_cancel_due_ns: int | None
    issues: tuple

    @property
    def flat(self):
        return None if self.position is None else self.position == 0


def _conflicts(old, new):
    # A source can finish an order before it learns the venue ID. Learning
    # the ID later is not a second identity, on a finished order either.
    return (
        old.strategy != new.strategy
        or old.remaining * new.remaining < 0
        or (old.oid is not None and old.oid != new.oid)
        or (not old.remaining and old.state != new.state)
    )


class InhibitAudit:
    """Ordered monotonic timestamps, one writer, complete cumulative account cuts."""

    def __init__(self, request_ns, baseline: Reconciliation):
        if not baseline.ready or _integer(request_ns) < 0:
            raise ValueError("need a verified baseline at inhibit")
        self._start = self._last = request_ns
        self._baseline = baseline.observed
        self._previous = self._baseline
        self._watermark = self._baseline.cut
        self._ack = None
        self._submissions = {}
        self._suspect = {}
        self._terminal_sides = set()
        # Bound pending orders report leaves after earlier executions.
        prior = _executions(self._baseline.fills)
        self._pending_limits = {
            o.client: abs(o.remaining) + prior.get(o.oid, 0)
            for o in self._baseline.orders if o.state in _PENDING_STATES
        }
        self._suspect_fills = set()
        self._dispositions = {}
        self._clear = None

    def _remember_pending(self, order, executed):
        # A larger estimate from another source or a later cut cannot
        # relax a previously observed pending limit.
        limit = abs(order.remaining) + executed
        self._pending_limits[order.client] = min(
            limit, self._pending_limits.get(order.client, limit)
        )

    def _advance(self, now):
        if _integer(now) < self._last:
            raise ValueError("clock reversal")
        self._last = now
        return now - self._start

    def acknowledge(self, now):
        elapsed = self._advance(now)
        if self._ack is None:
            self._ack = elapsed

    def cancel(self, now, client):
        _key(client)
        elapsed = self._advance(now)
        self._submissions.setdefault(client, []).append(elapsed)
        self._clear = None

    def disposition(self, now, client, status):
        if client not in self._submissions or not status:
            raise ValueError("unmatched disposition")
        elapsed = self._advance(now)
        self._dispositions.setdefault(client, []).append((elapsed, status))

    def observe(self, now, report: Reconciliation, *, scheduled_cancel_ns=None):
        """Return evidence at receipt. Only a fresh complete account cut can prove withdrawal."""
        due = (
            None if scheduled_cancel_ns is None else _integer(scheduled_cancel_ns) - _integer(now)
        )
        view = report.observed
        prev = self._previous
        if (prev.account, prev.market) != (view.account, view.market):
            raise ValueError("wrong account or market")
        elapsed = self._advance(now)
        issues = list(report.issues)
        if view.cut <= self._watermark:
            issues.append("stale cut")
        self._watermark = max(self._watermark, view.cut)
        orders = {o.client: o for o in view.orders}
        # Keep each disputed identity and terminal outcome. Partial fills
        # on the same side need just one representative per identity.
        # A revision at the accepted watermark can add evidence. The
        # stale-cut issue above still prevents it from proving clearance.
        executed = None
        if view.cut >= prev.cut:
            self._suspect_fills.update(view.fills)
            self._suspect_fills.update(report.disputed_fills)
            paired = set()
            for _, order, prior in report.disputed_pending:
                self._remember_pending(order, prior)
                paired.add(order)
            for order in chain(view.orders, report.disputed_orders):
                # Also handle legacy disputes without source totals. A
                # matching local row still needs its own independent bound.
                if order.state in _PENDING_STATES and (
                    order not in paired or orders.get(order.client) == order
                ):
                    if executed is None:
                        executed = _executions(view.fills)
                    self._remember_pending(order, executed.get(order.oid, 0))
                history = self._suspect.setdefault(order.client, {})
                # A proposed clean resolution must match the evidence. A bad
                # proposal should still allow a later correction.
                if report.ready and any(_conflicts(o, order) for o in history.values()):
                    continue
                side_or_final = order.remaining > 0 if order.remaining else order.state
                history[order.oid, order.strategy, side_or_final] = order
        missing = (
            {o.client for o in prev.orders} | self._submissions.keys() | self._suspect.keys()
        ) - orders.keys()
        if missing:
            issues.append("missing order history")
        if not self._suspect_fills.union(prev.fills).issubset(view.fills):
            issues.append("missing execution history")
        if view.position != prev.position + sum(
            f.lots for f in set(view.fills) - set(prev.fills)
        ):
            issues.append("unexplained position change")
        # A terminal order loses its sign. Test all executions against
        # earlier working sides, including those seen only during a dispute.
        sides = {(f.oid, f.lots > 0) for f in view.fills}
        conflicts = set()
        # A terminal acknowledgment may precede its venue ID. Keep the
        # sides from every source across clean cuts so a later fill must
        # still agree with all of them.
        for client, positive in self._terminal_sides:
            current = orders.get(client)
            if current and (current.oid, not positive) in sides:
                conflicts.add(client)
        terminal_sides = set()
        suspect = chain.from_iterable(rows.values() for rows in self._suspect.values())
        for o in chain(prev.orders, suspect):
            current = orders.get(o.client)
            if current and not current.remaining and o.remaining:
                terminal_sides.add((o.client, o.remaining > 0))
            if current and (
                _conflicts(o, current)
                or (o.remaining and (current.oid, o.remaining < 0) in sides)
            ):
                conflicts.add(o.client)
        # A pending quantity can be known only to the OMS. Retain it
        # through partial acknowledgments and compare cumulative fills once.
        if self._pending_limits:
            if executed is None:
                executed = _executions(view.fills)
            for client, limit in self._pending_limits.items():
                order = orders.get(client)
                if order and abs(order.remaining) + executed.get(order.oid, 0) > limit:
                    conflicts.add(client)
                    issues.append("pending quantity exceeded")
        if conflicts:
            issues.append("order identity or terminal conflict")
        unresolved = missing | conflicts | {o.client for o in view.orders if o.remaining}
        if issues:
            unresolved.update(o.client for o in prev.orders if o.remaining)
        else:
            self._terminal_sides.update(terminal_sides)
            self._previous = view
            self._suspect.clear()
            self._suspect_fills.clear()
        if issues or unresolved:
            self._clear = None
        elif self._clear is None or len(view.fills) > len(prev.fills):
            self._clear = elapsed
        elif len(view.orders) > len(prev.orders):
            # A new order may have opened and closed between clear cuts.
            # A rejected submission alone never reached the book.
            previous = {o.client for o in prev.orders}
            if any(o.client not in previous and o.state != "rejected" for o in view.orders):
                self._clear = elapsed
        initial = set(self._baseline.fills)
        known = {o.client for o in self._baseline.orders}
        return Withdrawal(
            elapsed,
            self._ack,
            {k: tuple(v) for k, v in self._submissions.items()},
            {k: tuple(v) for k, v in self._dispositions.items()},
            tuple(sorted(unresolved)),
            None if issues else sum(abs(o.remaining) for o in view.orders),
            tuple(f for f in self._previous.fills if f not in initial),
            tuple(o for o in self._previous.orders if o.client not in known),
            None if issues else view.position,
            self._clear,
            due,
            tuple(issues),
        )
