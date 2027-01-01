"""Exchange-style deterministic TWAP parent for Portfolio.

Install as a hook, then call start(desk). The first eligible block at
each scheduled instant issues one bounded IOC. A delay skips missed slots.
While a child is pending no further quantity is committed. Missed volume
can catch up at up to three times the normal slice. This models fixed
intervals using initial midpoint, with no random jitter or private venue
scheduler. A slice that another hook refuses (margin, a halt) is listed in
refused and counts as missed volume. Cancel stops future slices, in-flight fills still count.
"""

from .portfolio import Refused, positive

NS = 10**9


class Twap:
    def __init__(self, market, side, lots, seconds, *, limit=None):
        if side not in ("bid", "ask") or not 300 <= positive(seconds) <= 604800:
            raise ValueError("invalid side or duration")
        self.market, self.side, self.lots = market, side, positive(lots)
        self.duration = seconds * NS
        self.limit = None if limit is None else positive(limit)
        self.start_ns = None
        self.children = []
        self.refused = []
        self.canceled = False
        self.filled = self.slot = 0
        self._prior_fills = 0

    @property
    def remaining(self):
        return self.lots - self.filled

    def start(self, d):
        if self.start_ns is not None or self.canceled:
            raise ValueError("already started or canceled")
        b, a = d.depth(self.market)
        if not b or not a:
            raise ValueError("missing midpoint")
        value = (
            (b[0][0] + a[0][0]) * self.lots // (2 * 10 ** sum(d.decimals(self.market)))
        )
        if value < 100:
            raise ValueError("minimum parent value is 100")
        # Include the user limit and grid rounding in the minimum lot count.
        self.minimum = 10 * 10 ** sum(d.decimals(self.market))
        price = self._price(d, b, a)
        if price <= 0:
            raise ValueError("invalid child price")
        least = -(-self.minimum // price)
        self.count = min(1 + self.duration // (30 * NS), self.lots // least)
        if self.count < 2:
            raise ValueError("insufficient lots")
        self.start_ns = d.ts_ns
        self.on_clock(d)

    def _price(self, d, b, a):
        buy = self.side == "bid"
        num = (b[0][0] + a[0][0]) * (103 if buy else 97)
        price = num // 200 if buy else (num + 199) // 200
        if self.limit is not None:
            price = (min if buy else max)(price, self.limit)
        step = min(10 ** d.decimals(self.market)[0], 10 ** max(0, len(str(price)) - 5))
        return price // step * step if buy else (price + step - 1) // step * step

    def cancel(self):
        self.canceled = True

    def on_clock(self, d):
        if self.start_ns is None:
            return
        if self.children:
            # Only one IOC can be in flight. Earlier children were final
            # when we submitted the latest one, even if we cancel mid-slice.
            self.filled = self._prior_fills + d.states[self.children[-1]].filled
        if (
            self.canceled
            or self.market not in d.updated
            or not self.remaining
            or (self.children and self.children[-1] in d.open)
        ):
            return
        elapsed = d.ts_ns - self.start_ns
        i = min(self.count - 1, elapsed * (self.count - 1) // self.duration)
        if i < self.slot or elapsed > self.duration + self.duration // (self.count - 1):
            return
        self.slot = i + 1
        b, a = d.depth(self.market)
        if not b or not a:
            return
        price = self._price(d, b, a)
        size = min(
            self.slot * self.lots // self.count - self.filled,
            3 * self.lots // self.count,
        )
        # After a price move or partial fill, roll dust into the next
        # slot without advancing the target or breaking the catch-up cap.
        if size > 0 and price * size >= self.minimum:
            try:
                key = d.submit(self.market, self.side, price, size, "ioc", owner="twap")
            except Refused as exc:
                self.refused.append((d.ts_ns, size, str(exc)))
            else:
                self._prior_fills = self.filled
                self.children.append(key)
