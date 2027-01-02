"""Joint shocks at a completed Portfolio cut, without mutating the run.

Shock returns and funding are signed basis points, collateral values
and retained quantities are absolute fractions in bps. Shocks apply
to the current position, holding open reservations fixed at their limits.
Depegs convert pool equity to the reporting unit. Venue outages prevent
exits. Exit cost walks shocked historical depth and reports any residual.
Use a shared USD quote convention and supply complete current marks.
"""

from dataclasses import dataclass, field
from copy import copy
from fractions import Fraction
from .portfolio import positive
from .portfolio_margin import _DEFAULT_PRICE


@dataclass(frozen=True)
class Shock:
    moves: dict = field(default_factory=dict)
    funding: dict = field(default_factory=dict)
    collateral: dict = field(default_factory=dict)
    depth: dict = field(default_factory=dict)
    offline: tuple = ()

    def __post_init__(self):
        # A scenario loader may reuse its buffers for the next shock.
        for name in ("moves", "funding", "collateral", "depth"):
            object.__setattr__(self, name, dict(getattr(self, name)))
        # Validation and every exit simulation must see the same outages.
        offline = (self.offline,) if isinstance(self.offline, str) else tuple(self.offline)
        object.__setattr__(self, "offline", offline)


def stress(d, account, shock, *, levels=20):
    positive(levels)
    # The new timestamp precedes matching, and new positions precede
    # cash postings by other on_block hooks. Wait for on_clock.
    if d.stopped or d.ts_ns is None or not getattr(d, "_cut_complete", True):
        raise ValueError("healthy completed cut required")
    if (
        set(shock.moves) | set(shock.funding) | set(shock.depth) | set(shock.offline)
    ) - account.pools.keys() or set(shock.collateral) - account.cash.keys():
        raise ValueError("unknown shock target")
    for values in [shock.moves, shock.funding, shock.collateral, shock.depth]:
        if any(type(x) is not int for x in values.values()):
            raise ValueError("integer basis points required")
    if (
        any(v <= -10000 for v in shock.moves.values())
        or any(not 0 <= v <= 10000 for v in shock.depth.values())
        or any(v < 0 for v in shock.collateral.values())
    ):
        raise ValueError("invalid shock")
    # A mark source can post an actual funding payment. Finish reading
    # this cut before copying any pool or applying hypothetical funding.
    marks = {m: account.price(m, d.ts_ns) for m in account.pools}
    shadow = copy(account)
    shadow.cash = account.cash.copy()
    shadow.marks = {}
    # Instance and subclass price overrides can bypass shadow.marks
    # and read the live source again during health valuation.
    if getattr(shadow.price, "__func__", None) is not _DEFAULT_PRICE:
        shocked = shadow.marks
        shadow.price = lambda market, timestamp: shocked[market]
    exits = {}
    for m, pool in account.pools.items():
        factor = 10000 + shock.moves.get(m, 0)
        mark = positive(marks[m] * factor // 10000)
        shadow.marks[m] = mark
        q = d.positions[m]
        shadow.cash[pool] -= Fraction(q * mark * shock.funding.get(m, 0), 10000)
        left = abs(q)
        cost = 0
        if left and m not in shock.offline:
            ladder = d.depth(m, levels)[int(q < 0)]
            for px, sz in ladder:
                n = min(left, sz * shock.depth.get(m, 10000) // 10000)
                if not n:
                    continue
                price = positive(px * factor // 10000)
                cost += (mark - price if q > 0 else price - mark) * n
                left -= n
                if not left:
                    break
        exits[m] = dict(cost=cost, remaining=left, exited=abs(q) - left)
    pools = {}
    for pool in shadow.cash:
        h = shadow.health(d, pool)
        fx = Fraction(shock.collateral.get(pool, 10000), 10000)
        pools[pool] = dict(
            health=h, reporting_equity=h.equity * fx, breach=h.equity < h.maintenance
        )
    return dict(pools=pools, exits=exits, marks=shadow.marks)
