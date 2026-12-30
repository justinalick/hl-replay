"""Read-only audit of a single external quote-inhibit episode."""

from __future__ import annotations

from dataclasses import dataclass
from itertools import chain

from .account import Reconciliation, _integer, _key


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
        self._suspect_fills = set()
        self._conflicts = set()
        self._dispositions = {}
        self._clear = None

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
        # A disputed cut cannot prove closure, but can reveal new risk, from an
        # order already filled as well as a working one. Preserve its fills and
        # the first known venue identity until a clean cut resolves them.
        if view.cut > prev.cut:
            self._suspect_fills.update(view.fills)
            self._suspect_fills.update(report.disputed_fills)
            for order in chain(view.orders, report.disputed_orders):
                key = order.client
                if key not in self._suspect or self._suspect[key].oid is None:
                    self._suspect[key] = order
            # A single client cannot close two different venue orders. A
            # later snapshot containing just one cannot resolve the other.
            for order in report.disputed_orders:
                key = order.client
                if order.oid is not None and any(
                    other and other.oid is not None and other.oid != order.oid
                    for other in (orders.get(key), self._suspect[key])
                ):
                    self._conflicts.add(key)
        if self._conflicts:
            issues.append("order identity or terminal conflict")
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
        for o in (*prev.orders, *self._suspect.values()):
            current = orders.get(o.client)
            if current and (
                o.strategy != current.strategy
                or o.remaining * current.remaining < 0
                or (o.oid is not None and o.oid != current.oid)
                or (not o.remaining and o != current)
            ):
                issues.append("order identity or terminal conflict")
        unresolved = missing | self._conflicts | {o.client for o in view.orders if o.remaining}
        if issues:
            unresolved.update(o.client for o in prev.orders if o.remaining)
        else:
            self._previous = view
            self._suspect.clear()
            self._suspect_fills.clear()
        if issues or unresolved:
            self._clear = None
        elif self._clear is None:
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
