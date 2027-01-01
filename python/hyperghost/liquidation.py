"""Account-level liquidation scenarios on top of portfolio_margin.

Install hooks=(margin, Liquidator(margin, limits)). limits maps each
market to (minimum sell price, maximum buy price) on the venue grid.
Orders execute through the normal IOC path at configured latency. A pool
breach cancels outstanding instructions and freezes discretionary orders.
The first eligible pass can reduce large positions by 20%. Subsequent
passes during cooldown attempt the balance. Attempt each leg at the same
cut while the pool remains distressed. Backstop eligibility is
reported without fabricating fills. A leg the venue refuses, as in a
halted market, is tried again at the next cut. The simulator rejects an
order worth under $10 at its limit, so keep limits near the market. The caller supplies marks and tiers.
"""

from fractions import Fraction

from .portfolio import Refused, Request, positive

NS = 10**9


def bankruptcy(q, mark, equity):
    """Zero-equity mark, holding all other pool marks fixed."""
    if not q:
        return None
    return Fraction(mark) - Fraction(equity, q)


class Liquidator:
    def __init__(self, margin, limits, *, threshold=100000 * 10**6, cooldown=30 * NS):
        self.margin = margin
        self.limits = {
            m: (positive(lo), positive(hi)) for m, (lo, hi) in limits.items()
        }
        if set(self.limits) != set(margin.pools) or any(
            lo > hi for lo, hi in self.limits.values()
        ):
            raise ValueError("liquidation limits required for each market")
        self.threshold = positive(threshold)
        self.cooldown = positive(cooldown)
        self._assessed_at = None
        self.until = -1
        self.blocked = set()
        self.attempts = []
        self.pending = {}
        self.executions = []
        self._sending = None

    def before_submit(self, d, r):
        # Consume the exemption during admission. Later on_submit hooks
        # run before submit returns and can send orders of their own.
        if self._sending is not None and r == self._sending:
            self._sending = None
            return
        pool = self.margin.pools.get(r.market)
        if pool in self.blocked:
            raise Refused("pool in liquidation")
        # A strategy's on_clock may precede ours. At a new cut, check
        # current maintenance before admitting even a reducing order.
        if self._assessed_at != d.ts_ns and r.market in self.margin.pools:
            health = self.margin.health(d, pool)
            if health.equity < health.maintenance:
                raise Refused("pool in liquidation")

    def on_clock(self, d):
        for f in d.new_fills:
            if f.key in self.pending:
                mark = self.pending[f.key]
                self.executions.append((f, (f.price - mark) * f.signed))
                if d.positions[f.key.market]:
                    self.until = d.ts_ns + self.cooldown
        self.pending = {k: v for k, v in self.pending.items() if k in d.open}

        def assess(pool):
            health = self.margin.health(d, pool)
            if health.equity >= health.maintenance:
                # Other markets can mark this pool healthy before a slow IOC
                # reaches the venue. Keep that exposure fenced until terminal.
                if not any(self.margin.pools[k.market] == pool for k in self.pending):
                    self.blocked.discard(pool)
                return None
            if pool not in self.blocked:
                for m, a in self.margin.pools.items():
                    if a == pool:
                        d.withdraw_all(m)
                self.blocked.add(pool)
            return health

        # Fence all breached pools before the first submission hook runs.
        # Admission hooks can post cash even when they refuse an order.
        checks = {pool: assess(pool) for pool in self.margin.cash}
        refresh = False
        for pool, health in checks.items():
            if refresh:
                health = assess(pool)
            if health is None:
                continue
            for m, a in self.margin.pools.items():
                if (
                    a != pool
                    or not d.positions[m]
                    or any(k.market == m for k in self.pending)
                ):
                    continue
                q = d.positions[m]
                mark = self.margin.price(m, d.ts_ns)
                lots = abs(q)
                if lots * mark > self.threshold and d.ts_ns >= self.until:
                    lots = max(1, lots // 5)
                side = "ask" if q > 0 else "bid"
                price = self.limits[m][int(q < 0)]
                self._sending = Request(m, side, price, lots, "ioc", "liquidator")
                refresh = True
                try:
                    k = d.submit(m, side, price, lots, "ioc", owner="liquidator")
                except Refused:
                    pass  # a halted market: try again at the next cut
                else:
                    self.pending[k] = mark
                    self.attempts.append(
                        (
                            d.ts_ns,
                            k,
                            lots,
                            bankruptcy(q, mark, health.equity),
                            3 * health.equity < 2 * health.maintenance,
                        )
                    )
                finally:
                    self._sending = None
                # A hook may restore this pool even on a refused last leg.
                # Record accepted IOCs before deciding to release the fence.
                health = assess(pool)
                if health is None:
                    break
        self._assessed_at = d.ts_ns
