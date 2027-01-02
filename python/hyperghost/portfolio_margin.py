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
from .portfolio import _check_cash, positive


class Health(NamedTuple):
    equity: int
    initial: Fraction
    maintenance: Fraction

    @property
    def free(self):
        return self.equity - self.initial


def _requirements(current, peak, tiers):
    for value in (current, peak):
        if type(value) is not int or value < 0:
            raise ValueError("invalid notional")
    remaining = current
    mm = Fraction()
    for floor, leverage in reversed(tiers):
        if remaining > floor:
            mm += Fraction(remaining - floor, 2 * leverage)
            remaining = floor
    lev = next(l for f, l in reversed(tiers) if peak >= f)
    return Fraction(peak, lev), mm


def _validate_tiers(tiers):
    if (
        not tiers
        or tiers[0][0] != 0
        or any(type(f) is not int or type(l) is not int or l <= 0 for f, l in tiers)
        or any(f >= g or l < k for (f, l), (g, k) in zip(tiers, tiers[1:]))
    ):
        raise ValueError("invalid leverage tiers")


def requirements(notional, tiers):
    """Return exact initial and maintenance margin for one notional.

    Supply (floor, leverage) pairs starting at zero with strictly increasing
    floors and positive, nonincreasing leverage. Both values are integers.
    """
    tiers = tuple((f, l) for f, l in tiers)
    _validate_tiers(tiers)
    return _requirements(notional, notional, tiers)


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
            _validate_tiers(self.tiers[m])
        self.marks = marks
        self.history = []

    def price(self, m, t):
        return positive(self.marks(m, t) if callable(self.marks) else self.marks.get(m))

    def post(self, m, delta):
        if type(delta) is not int:
            raise ValueError("cash must be integer atoms")
        self.cash[self.pools[m]] += delta

    def health(self, d, pool, extra=None):
        return self._healths(d, (pool,), extra)[pool]

    def _healths(self, d, pools, extra=None):
        markets = {pool: [] for pool in pools}
        orders = {}
        for m, a in self.pools.items():
            if a in markets:
                markets[a].append(m)
                orders[m] = []

        # A later mark can post funding or withdraw orders for any
        # market. Read active marks in pool order, then value the orders
        # still working. A withdrawal can also make a later mark unnecessary.
        marks = {}
        if (
            type(self.marks) is not dict
            or getattr(self.price, "__func__", None) is not _DEFAULT_PRICE
        ):
            for names in markets.values():
                for m in names:
                    if d.positions[m] or (extra and extra.market == m) or any(
                        k.market == m for k in d.open
                    ):
                        marks[m] = self.price(m, d.ts_ns)

        for k, r in d.open.items():
            if k.market in orders:
                orders[k.market].append((r, r.lots - d.states[k].filled))
        if extra and extra.market in orders:
            orders[extra.market].append((extra, extra.lots))
        return {
            pool: self._health(d, pool, names, orders, marks)
            for pool, names in markets.items()
        }

    def _health(self, d, pool, names, working, marks):
        marked = 0
        initial = maintenance = Fraction()
        for m in names:
            q = d.positions[m]
            orders = working[m]
            if not q and not orders:
                continue
            px = marks[m] if m in marks else self.price(m, d.ts_ns)
            marked += q * px
            # Both sides can execute. Charge every adverse leg, even on
            # round trips. Favorable limits give no offset.
            low = high = q
            loss = 0
            for r, n in orders:
                if r.side == "bid":
                    high += n
                    loss += max(0, r.price - px) * n
                elif r.side == "ask":
                    low -= n
                    loss += max(0, px - r.price) * n
            # Leverage never increases across tiers, so initial margin
            # peaks at the endpoint with the larger absolute position.
            peak = max(abs(low), abs(high))
            im, mm = _requirements(abs(q) * px, peak * px, self.tiers[m])
            initial += im + loss
            maintenance += mm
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
        pool = self.pools[m]
        free = self.health(d, pool, r).free
        _check_cash(d, self.cash, pool, free, "insufficient free margin")

    def on_block(self, d):
        for f in d.new_fills:
            if f.key.market in self.pools:
                self.post(f.key.market, -f.signed * f.price)
        if getattr(self.health, "__func__", None) is _DEFAULT_HEALTH:
            self.history.append((d.ts_ns, self._healths(d, self.cash)))
            return

        # A custom health implementation still owns its own mark reads.
        # A later pool's mark can deliver funding for an earlier pool.
        # Include those payments without invoking any price source twice.
        health = {}
        balances = {}
        for pool in self.cash:
            health[pool] = self.health(d, pool)
            balances[pool] = self.cash[pool]
        for pool, balance in balances.items():
            delta = self.cash[pool] - balance
            if delta:
                h = health[pool]
                health[pool] = h._replace(equity=h.equity + delta)
        self.history.append((d.ts_ns, health))


_DEFAULT_PRICE = Margin.price
_DEFAULT_HEALTH = Margin.health
