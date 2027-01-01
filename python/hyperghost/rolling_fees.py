"""Daily UTC fee tiers and priority expenditure for Portfolio.

Install RollingFees([(0,150,450),(5000000,-10,300)]) for illustrative
maker/taker rates in ppm and inclusive volume floors in micro-dollars.
Use one account, USD quotes, historical weights and signed adjustments.
history maps UTC day numbers to prior weighted volume as integers or
Fractions. Supply completed days from volume for a warm start.
Fee changes take effect at midnight after completed
days, never midway through a block. Priority is recorded separately,
including orders that never trade. Totals in micro-dollars as Fractions.
"""

from fractions import Fraction
from collections import defaultdict

DAY = 86400 * 10**9


class RollingFees:
    def __init__(self, tiers, *, history=None, weights=None, days=14):
        self.tiers = tuple(tuple(x) for x in tiers)
        self.days = days
        self.volume = defaultdict(Fraction, history or {})
        self.weights = dict(weights or {})
        if (
            type(days) is not int
            or days <= 0
            or not self.tiers
            or any(
                len(row) != 3 or any(type(v) is not int for v in row)
                for row in self.tiers
            )
            or self.tiers[0][0] != 0
            or any(a[0] >= b[0] for a, b in zip(self.tiers, self.tiers[1:]))
            or any(
                type(k) is not int or type(v) not in (int, Fraction) or v < 0
                for k, v in self.volume.items()
            )
            or any(type(w) is not int or w <= 0 for w in self.weights.values())
        ):
            raise ValueError("invalid fee schedule")
        self.trading = self.priority = Fraction()
        self.raw = {}
        self._priority_counters = {}
        self.day = None
        self._last_ns = None
        self.rows = []

    def advance(self, t):
        if type(t) is not int or t < 0:
            raise ValueError("fee clock requires nonnegative integer nanoseconds")
        day = t // DAY
        if self.day is None and any(k >= day for k in self.volume):
            raise ValueError("history includes current or future day")
        if self._last_ns is not None and t < self._last_ns:
            raise ValueError("fee clock reversed")
        if self.day != day:
            self.volume = defaultdict(
                Fraction,
                {k: v for k, v in self.volume.items() if day - self.days <= k < day},
            )
            v = sum(self.volume.values())
            self.tier = next(row for row in reversed(self.tiers) if v >= row[0])
            self.day = day
        self._last_ns = t
        return self.tier

    def on_block(self, d):
        # Validate the whole cut before rolling the UTC day or publishing
        # any charges. A reset can occur in the last updated market.
        counters = {}
        charges = []
        for m in d.updated:
            placement, taking = d.priority(m)
            old_placement, old_taking = counters.get(
                m, self._priority_counters.get(m, (0, 0))
            )
            if placement < old_placement or taking < old_taking:
                raise ValueError("priority counter reset")
            value = placement + taking
            delta = value - old_placement - old_taking
            counters[m] = (placement, taking)
            if delta:
                paid = Fraction(delta, 100 * 10 ** sum(d.decimals(m)))
                charges.append((m, paid))
        # Each market has one scale for the whole cut. Keep weighted
        # notionals in ticks times lots until combining like scales.
        fills = []
        scales = {}
        weighted = {}
        for f in d.new_fills:
            m = f.key.market
            if m not in scales:
                scales[m] = 10 ** sum(d.decimals(m))
            scale = scales[m]
            raw = f.price * f.lots
            fills.append((f, Fraction(raw, scale)))
            weighted[scale] = weighted.get(scale, 0) + raw * self.weights.get(m, 1)
        if fills:
            volume = sum(
                Fraction(raw * 1000000, scale) for scale, raw in weighted.items()
            )

        _, maker, taker = self.advance(d.ts_ns)
        self._priority_counters.update(counters)
        for m, pair in counters.items():
            self.raw[m] = sum(pair)
        for m, paid in charges:
            self.priority += paid
            self.rows.append((d.ts_ns, m, "priority", paid))
        if fills:
            self.volume[self.day] += volume
        for f, usd in fills:
            charge = usd * (maker if f.liquidity == "maker" else taker)
            self.trading += charge
            self.rows.append((d.ts_ns, f.key, f.liquidity, charge))
