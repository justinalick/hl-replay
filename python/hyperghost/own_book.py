"""Counterfactual IOC matching on an ownership-tagged FIFO copy of one market."""

from __future__ import annotations

from dataclasses import dataclass, replace
from decimal import MAX_PREC, Context, Decimal


def _positive(x):
    value = Decimal(str(x))
    if not value.is_finite() or value <= 0:
        raise ValueError("expected a finite positive price or size")
    return value


@dataclass(frozen=True)
class Owner:
    account: str
    strategy: str

    def __post_init__(self):
        if not all(
            isinstance(v, str) and v.strip() for v in (self.account, self.strategy)
        ):
            raise ValueError("missing ownership")


@dataclass(frozen=True)
class Resting:
    oid: int
    side: str
    price: Decimal
    size: Decimal
    owner: Owner | None


@dataclass(frozen=True)
class Match:
    maker: Resting
    taker: Owner
    size: Decimal
    internal: bool
    fee: Decimal


@dataclass(frozen=True)
class Sweep:
    fills: tuple[Match, ...]
    canceled: tuple[Resting, ...]
    remaining: Decimal
    unknown_oid: int | None


class OwnBook:
    """Copy Live.l4 tuples in book priority order. Unmapped orders are unknown."""

    def __init__(self, rows, owners, desk_accounts):
        if isinstance(desk_accounts, str):
            # frozenset("desk") is the letters d, e, s and k: the desk's own
            # orders would count as outside size.
            raise ValueError("desk accounts must be a collection of names")
        self.desk = frozenset(desk_accounts)
        if not self.desk or not all(
            isinstance(a, str) and a.strip() for a in self.desk
        ):
            raise ValueError("missing desk scope")
        self._orders = {}
        last = {}
        for side, price, oid, size in rows:
            price, size = _positive(price), _positive(size)
            if (
                type(oid) is not int
                or oid in self._orders
                or side not in ("bid", "ask")
            ):
                raise ValueError("invalid L4 row")
            rank = price.copy_negate() if side == "bid" else price
            if side in last and rank < last[side]:
                raise ValueError("expected best first")
            last[side] = rank
            owner = owners.get(oid)
            if owner is not None and not isinstance(owner, Owner):
                raise ValueError("invalid owner")
            self._orders[oid] = Resting(oid, side, price, size, owner)

    @classmethod
    def from_frame(cls, frame, owners, desk_accounts):
        rows = (
            frame.sort("side", "level", "place")
            .select("side", "px", "oid", "sz")
            .iter_rows()
        )
        return cls(rows, owners, desk_accounts)

    def orders(self, view="public"):
        """Public, external and unknown views, preserving queue order."""
        if view not in ("public", "external", "unknown"):
            raise ValueError("invalid book view")
        return tuple(
            o
            for o in self._orders.values()
            if view == "public"
            or (view == "unknown" and o.owner is None)
            or (
                view == "external"
                and o.owner is not None
                and o.owner.account not in self.desk
            )
        )

    def levels(self, view="external"):
        totals = {}
        exact = Context(prec=MAX_PREC)
        for o in self.orders(view):
            key = o.side, o.price
            totals[key] = exact.add(totals.get(key, Decimal(0)), o.size)
        return totals

    def sweep(self, taker: Owner, side, limit, size, *, taker_ppm=0):
        """Apply an IOC to the copy. Stop at the first unclassified crossing order."""
        limit, remaining = _positive(limit), _positive(size)
        if (
            side not in ("bid", "ask")
            or taker.account not in self.desk
            or type(taker_ppm) is not int
        ):
            raise ValueError("invalid taker")
        fills = []
        canceled = []
        unknown = None
        # A rounded remainder can create or destroy liquidity for the next
        # sweep. Keep all book arithmetic independent of caller precision.
        exact = Context(prec=MAX_PREC)
        rate = Decimal(f"{taker_ppm}e-6")
        for maker in self.orders():
            if maker.side == side:
                continue
            if (side == "bid" and maker.price > limit) or (
                side == "ask" and maker.price < limit
            ):
                break
            if maker.owner is None:
                unknown = maker.oid
                break
            if maker.owner.account == taker.account:
                canceled.append(self._orders.pop(maker.oid))
                continue
            qty = min(remaining, maker.size)
            fills.append(
                Match(
                    maker,
                    taker,
                    qty,
                    maker.owner.account in self.desk,
                    exact.multiply(exact.multiply(maker.price, qty), rate),
                )
            )
            if qty == maker.size:
                del self._orders[maker.oid]
            else:
                self._orders[maker.oid] = replace(maker, size=exact.subtract(maker.size, qty))
            remaining = exact.subtract(remaining, qty)
            if not remaining:
                break
        return Sweep(tuple(fills), tuple(canceled), remaining, unknown)
