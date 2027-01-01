"""Replay scheduled account withdrawals as a Portfolio hook.

Record renewal outcomes via schedule(now_ns, deadline_ns, accepted=...).
A failed renewal keeps the old schedule. Call disconnect(desk) to start
an exposure interval. Expiry occurs before matching the first cut at or
after the deadline, including during a strategy disconnect. The intervention
withdraws pending instructions too, a stronger assumption than canceling
resting orders alone. Suppress disconnected strategy calls externally.
"""

NS = 10**9
DAY = 86400 * NS


class DeadMan:
    def __init__(self):
        self.deadline = None
        self.now = -1
        self.counts = {}
        self.history = []
        self.offline = None
        self.exposure = {}

    def schedule(self, now, deadline, *, accepted=True):
        if (
            type(now) is not int
            or now < max(0, self.now)
            or (self.deadline is not None and now >= self.deadline)
        ):
            raise ValueError("process outstanding expiry first")
        self.now = now
        if not accepted:
            return False
        if deadline is not None and (
            type(deadline) is not int
            or deadline - now < 5 * NS
            or self.counts.get(deadline // DAY, 0) >= 10
        ):
            raise ValueError("invalid deadline or daily trigger budget")
        self.deadline = deadline
        return True

    def disconnect(self, d):
        if self.offline is None:
            self.offline = (d.ts_ns, dict(d.positions))
            self.exposure = dict.fromkeys(d.positions, 0)

    def before_match(self, d):
        if d.ts_ns < self.now:
            raise ValueError("clock reversed")
        self.now = d.ts_ns
        t = self.deadline
        if t is None or self.now < t:
            return
        keys = tuple(d.open)
        # A pending cancel can outlive its filled order. Withdraw the
        # instruction even if the market has no remaining open orders.
        markets = {k.market for k in keys}
        markets.update(k.market for k in d._pending_cancels)
        for m in sorted(markets):
            d.withdraw_all(m)
        self.counts[t // DAY] = self.counts.get(t // DAY, 0) + 1
        self.history.append((t, self.now, keys, dict(d.positions)))
        self.deadline = None

    def on_block(self, d):
        if self.offline:
            self.exposure = {m: q - self.offline[1][m] for m, q in d.positions.items()}

    def reconnect(self):
        self.offline = None
