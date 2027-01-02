"""Independent drop copy for normalized private account records, in integer lots.

Scope one journal to one account, instrument and opening checkpoint. Replay
the durable journal on restart. Compare complete cuts at the same gateway
watermark, never two rolling snapshots taken on opposite sides of a fill.
"""

from __future__ import annotations

from dataclasses import dataclass, field, replace


def _integer(value):
    if type(value) is not int:
        raise ValueError("expected integer units")
    return value


def _key(value):
    if not isinstance(value, str) or not value.strip():
        raise ValueError("empty identifier")
    return value


def _executions(fills):
    totals = {}
    for fill in fills:
        totals[fill.oid] = totals.get(fill.oid, 0) + abs(fill.lots)
    return totals


_PENDING_STATES = ("pending", "cancel_pending")


@dataclass(frozen=True)
class Order:
    client: str
    oid: str | None
    strategy: str
    remaining: int  # signed, positive buys
    state: str = "open"

    def __post_init__(self):
        _key(self.client)
        _key(self.strategy)
        if self.oid is not None:
            _key(self.oid)
        if self.state not in (
            "pending",
            "open",
            "cancel_pending",
            "filled",
            "canceled",
            "rejected",
        ):
            raise ValueError("unknown order state")
        if self.oid is None and self.state in ("open", "filled"):
            raise ValueError("missing venue id")
        if bool(_integer(self.remaining)) != (
            self.state in ("pending", "open", "cancel_pending")
        ):
            raise ValueError("invalid leaves for state")


@dataclass(frozen=True)
class Fill:
    trade: str
    oid: str
    lots: int

    def __post_init__(self):
        _key(self.trade)
        _key(self.oid)
        if not _integer(self.lots):
            raise ValueError("zero fill")


@dataclass(frozen=True)
class Snapshot:
    account: str
    market: str
    cut: int
    position: int
    balances: tuple[tuple[str, int], ...]
    orders: tuple[Order, ...]
    fills: tuple[Fill, ...]

    def __post_init__(self):
        _key(self.account)
        _key(self.market)
        _integer(self.position)
        # Validation and consumers must see the same cut, even when an
        # adapter supplies iterators or reuses mutable input buffers.
        balances = tuple((asset, units) for asset, units in self.balances)
        object.__setattr__(self, "balances", balances)
        object.__setattr__(self, "orders", tuple(self.orders))
        object.__setattr__(self, "fills", tuple(self.fills))
        if _integer(self.cut) < 0 or not self.balances:
            raise ValueError("missing watermark or balances")
        for asset, units in self.balances:
            _key(asset)
            _integer(units)
        keys = (
            [a for a, _ in self.balances],
            [o.client for o in self.orders],
            [o.oid for o in self.orders if o.oid is not None],
            [(f.oid, f.trade) for f in self.fills],
        )
        if any(len(set(k)) != len(k) for k in keys):
            raise ValueError("duplicate snapshot key")


@dataclass(frozen=True)
class Reconciliation:
    observed: Snapshot
    issues: tuple[str, ...]
    # Preserve conflicting evidence separately from the journal's own cut.
    disputed_orders: tuple[Order, ...] = field(default=(), repr=False)
    disputed_fills: tuple[Fill, ...] = field(default=(), repr=False)
    # Source, pending order and the lots already executed in that source.
    disputed_pending: tuple[tuple[str, Order, int], ...] = field(default=(), repr=False)

    def __post_init__(self):
        # A report is shared between consumers. Neither a reused input buffer
        # nor one consumer iterating it may change the evidence for another.
        object.__setattr__(self, "issues", tuple(self.issues))
        object.__setattr__(self, "disputed_orders", tuple(self.disputed_orders))
        object.__setattr__(self, "disputed_fills", tuple(self.disputed_fills))
        pending = tuple((s, o, n) for s, o, n in self.disputed_pending)
        object.__setattr__(self, "disputed_pending", pending)
        if not self.issues and (self.disputed_orders or self.disputed_fills or pending):
            raise ValueError("disputed evidence requires an issue")
        for source, order, lots in pending:
            if (
                source not in ("oms", "venue")
                or order.state not in _PENDING_STATES
                or _integer(lots) < 0
            ):
                raise ValueError("invalid disputed pending evidence")

    @property
    def ready(self):
        return not self.issues


class DropCopy:
    """Single-writer journal consumer. A disconnect invalidates prior comparisons."""

    def __init__(self, account, market, opening_position):
        self.scope = (_key(account), _key(market))
        self.opening = _integer(opening_position)
        self._orders = {}
        self._unbound_side = {}
        self._clients = {}
        self._directions = {}
        self._executed = set()
        self._fills = {}
        self._issues = set()
        self._early_lots = {}
        self._unbound_sizes = {}
        self._last = -1
        self._resume_after = -1

    def disconnect(self):
        self._resume_after = self._last

    def _direction(self, oid, lots):
        # Absolute leaves already include early executions. Check the side
        # when either half arrives, without applying those fills again.
        if lots and self._directions.setdefault(oid, lots > 0) != (lots > 0):
            self._issues.add(f"side conflict {oid}")

    def ingest(self, account, market, event):
        """Order events are absolute leaves AFTER all preceding executions."""
        if (account, market) != self.scope:
            raise ValueError("wrong drop-copy scope")
        if isinstance(event, Order):
            old = self._orders.get(event.client)
            # A terminal update can zero leaves before a venue ID arrives.
            # Keep the original side through that intermediate update.
            if event.oid is None:
                if event.remaining:
                    self._unbound_side.setdefault(event.client, event.remaining)
            else:
                side = self._unbound_side.pop(event.client, 0)
                if side:
                    self._direction(event.oid, side)
            if old and (
                (old.oid is not None and old.oid != event.oid)
                or old.strategy != event.strategy
                or (not old.remaining and old.state != event.state)
                or old.remaining * event.remaining < 0
                # Absolute leaves cannot restore lots consumed by prior fills.
                or abs(event.remaining) > abs(old.remaining)
            ):
                self._issues.add(f"order conflict {event.client}")
            if (
                event.oid is not None
                and self._clients.setdefault(event.oid, event.client) != event.client
            ):
                self._issues.add(f"venue id reused {event.oid}")
                return
            if event.oid is not None:
                # Zero leaves do not distinguish a rejected order from a
                # partially executed cancellation. Only the latter can trade.
                if event.state == "rejected" and event.oid in self._executed:
                    self._issues.add(f"execution on rejected order {event.oid}")
                self._direction(event.oid, event.remaining or (old.remaining if old else 0))
            # Once bound, each execution decrements leaves in the fill
            # handler. A status alone cannot consume the outstanding lots.
            # Before binding, fills instead accumulate by venue ID. A
            # working acknowledgement already includes these executions.
            early = self._early_lots.pop(event.oid, 0)
            # A cancellation can remove unused leaves, but cannot undo
            # executions. Keep the bound if cancellation precedes the ID.
            if old and old.oid is None:
                if event.oid is None:
                    if old.remaining and not event.remaining:
                        self._unbound_sizes[event.client] = abs(old.remaining)
                else:
                    limit = self._unbound_sizes.pop(event.client, abs(old.remaining))
                    # The acknowledgement already excludes earlier fills.
                    # Together they cannot exceed the pending instruction.
                    if limit and abs(early) + abs(event.remaining) > limit:
                        self._issues.add(f"early overfill {event.oid}")
            # The first status may already be terminal. Agreement on zero
            # leaves alone cannot account for the position change.
            if event.state == "filled" and event.oid not in self._executed:
                self._issues.add(f"missing execution {event.oid}")
            if event.state == "filled" and old and old.remaining != early:
                self._issues.add(f"unexecuted leaves {event.oid}")
            self._orders[event.client] = event
        elif isinstance(event, Fill):
            key = (event.oid, event.trade)
            if key in self._fills:
                if self._fills[key] != event:
                    self._issues.add(f"fill conflict {key}")
                return
            self._fills[key] = event
            self._executed.add(event.oid)
            self._direction(event.oid, event.lots)
            client = self._clients.get(event.oid)
            if client is not None:
                order = self._orders[client]
                if order.state == "rejected":
                    self._issues.add(f"execution on rejected order {event.oid}")
                    return
                leaves = order.remaining - event.lots
                if order.remaining * event.lots <= 0 or leaves * order.remaining < 0:
                    self._issues.add(f"invalid fill {key}")
                else:
                    self._orders[client] = replace(
                        order,
                        remaining=leaves,
                        state=order.state if leaves else "filled",
                    )
            else:
                self._early_lots[event.oid] = self._early_lots.get(event.oid, 0) + event.lots
        else:
            raise TypeError("expected Order or Fill")

    def reconcile(self, cut, balances, oms: Snapshot, venue: Snapshot):
        """Compare the private stream, OMS and venue at a common complete cut."""
        observed = Snapshot(
            *self.scope,
            cut,
            self.opening + sum(f.lots for f in self._fills.values()),
            tuple(balances),
            tuple(self._orders.values()),
            tuple(self._fills.values()),
        )
        issues = set(self._issues)
        if cut <= self._resume_after or cut < self._last:
            issues.add("stale cut")
        self._last = max(self._last, cut)
        known = {o.oid for o in observed.orders}
        for f in observed.fills:
            if f.oid not in known:
                issues.add(f"unmatched fill {f.oid}")
        disputed_orders = []
        disputed_fills = []
        disputed_pending = []
        for source, snap in (("oms", oms), ("venue", venue)):
            if (snap.account, snap.market) != self.scope or snap.cut != cut:
                issues.add(f"{source} scope or watermark")
                continue
            if snap.position != observed.position:
                issues.add(f"{source} position")
            if dict(snap.balances) != dict(observed.balances):
                issues.add(f"{source} balances")
            orders = {o.client: o for o in snap.orders}
            fills = {(f.oid, f.trade): f for f in snap.fills}
            disputed_history = False
            for kind, local, remote, disputed in (
                ("order", self._orders, orders, disputed_orders),
                ("fill", self._fills, fills, disputed_fills),
            ):
                for key, event in remote.items():
                    if local.get(key) != event:
                        disputed_history = True
                        issues.add(f"{source} {kind} {key}")
                        disputed.append(event)
                for key in local.keys() - remote.keys():
                    disputed_history = True
                    issues.add(f"{source} {kind} {key}")
            # A matching pending row can still have different fills. Count
            # the whole source history, including trades shared with us.
            if disputed_history:
                pending = [o for o in snap.orders if o.state in _PENDING_STATES]
                if pending:
                    executed = _executions(snap.fills)
                    disputed_pending.extend(
                        (source, o, executed.get(o.oid, 0)) for o in pending
                    )
        return Reconciliation(
            observed,
            tuple(sorted(issues)),
            disputed_orders=tuple(disputed_orders),
            disputed_fills=tuple(disputed_fills),
            disputed_pending=tuple(disputed_pending),
        )
