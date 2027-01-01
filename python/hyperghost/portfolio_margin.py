"""Conservative linear-perp accounting hook for Portfolio.

Use Margin({"cross": 100000000}, {"BTC":"cross","ETH":"cross"},
{"BTC": ((0, 20),), "ETH": ((0, 10),)}, marks) where marks is a mapping
of fresh integer mark ticks or a callable (market, timestamp) -> ticks.
Use a distinct pool for each isolated market. Values in micro-quote units
(ticks times lots), one collateral denomination per pool. Initial margin
uses the whole position's tier. Maintenance integrates through tier floors.
Opening orders reserve the worst side and adverse limit-to-mark movement.
Working orders continue to reserve until terminal. External fees/funding
can be debited with post(). No offset credits or protocol-specific rounding.
"""

from fractions import Fraction
from typing import NamedTuple
from .portfolio import Refused, positive


class Health(NamedTuple):
    equity: int
    initial: Fraction
    maintenance: Fraction

    @property
    def free(self):
        return self.equity - self.initial


def requirements(notional, tiers):
    if type(notional) is not int or notional < 0:
        raise ValueError("invalid notional")
    remaining = notional
    mm = Fraction()
    for floor, leverage in reversed(tiers):
        if remaining > floor:
            mm += Fraction(remaining - floor, 2 * leverage)
            remaining = floor
    lev = next(l for f, l in reversed(tiers) if notional >= f)
    return Fraction(notional, lev), mm


class Margin:
    def __init__(self, collateral, pools, tiers, marks):
        self.cash = dict(collateral)
        self.pools = dict(pools)
        self.tiers = {m: tuple((f, l) for f, l in t) for m, t in tiers.items()}
        if (
            not self.pools
            or any(type(v) is not int or v < 0 for v in self.cash.values())
            or not set(self.pools.values()) <= self.cash.keys()
        ):
            raise ValueError("invalid collateral pools")
        for m in self.pools:
            t = self.tiers[m]
            if (
                not t
                or t[0][0] != 0
                or any(type(f) is not int or type(l) is not int or l <= 0 for f, l in t)
                or any(f >= g or l < k for (f, l), (g, k) in zip(t, t[1:]))
            ):
                raise ValueError("invalid leverage tiers")
        self.marks = marks
        self.history = []

    def price(self, m, t):
        return positive(self.marks(m, t) if callable(self.marks) else self.marks.get(m))

    def post(self, m, delta):
        if type(delta) is not int:
            raise ValueError("cash must be integer atoms")
        self.cash[self.pools[m]] += delta

    def health(self, d, pool, extra=None):
        marked = 0
        initial = maintenance = Fraction()
        for m, a in self.pools.items():
            if a != pool:
                continue
            q = d.positions[m]
            orders = [
                (r, r.lots - d.states[k].filled)
                for k, r in d.open.items()
                if k.market == m
            ]
            if extra and extra.market == m:
                orders.append((extra, extra.lots))
            if not q and not orders:
                continue
            px = self.price(m, d.ts_ns)
            marked += q * px
            im, mm = requirements(abs(q) * px, self.tiers[m])
            maintenance += mm
            # Both sides can execute. Bound the position by its two
            # extremes and charge every adverse leg, including round trips.
            # Favorable executions never finance another working order.
            loss = 0
            for side, sign in (("bid", 1), ("ask", -1)):
                legs = [(r.price, n) for r, n in orders if r.side == side]
                position = q + sign * sum(n for _, n in legs)
                loss += sum(max(0, sign * (limit - px)) * n for limit, n in legs)
                im = max(im, requirements(abs(position) * px, self.tiers[m])[0])
            initial += im + loss
        # A mark callback can post funding for this cut.
        return Health(self.cash[pool] + marked, initial, maintenance)

    def before_submit(self, d, r):
        m = r.market
        if m not in self.pools:
            if sum(d.decimals(m)) == 6:
                raise ValueError("unmapped perp")
            return
        if sum(d.decimals(m)) != 6:
            raise ValueError("margin expects perp units")
        q = d.positions[m]
        reducing = (q > 0 and r.side == "ask") or (q < 0 and r.side == "bid")
        if reducing and r.lots + sum(
            x.lots - d.states[k].filled
            for k, x in d.open.items()
            if x.market == m and x.side == r.side
        ) <= abs(q):
            return
        if self.health(d, self.pools[m], r).free < 0:
            raise Refused("insufficient free margin")

    def on_block(self, d):
        for f in d.new_fills:
            if f.key.market in self.pools:
                self.post(f.key.market, -f.signed * f.price)
        self.history.append((d.ts_ns, {a: self.health(d, a) for a in self.cash}))
