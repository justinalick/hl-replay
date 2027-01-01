"""Lead-lag and executable reaction windows on receipt-time ladders.

Quote timestamps must be synchronized local receipts in nanoseconds.
Use prices and sizes in common units. Positive lag compares leader
changes to later follower changes. Edges require simultaneous displayed
size on both venues net of the supplied round-trip cost per unit. This
is descriptive and does not simulate queue consumption or in-flight risk.
"""

from bisect import bisect_right
from dataclasses import dataclass
from fractions import Fraction
from math import isfinite, sqrt


@dataclass(frozen=True)
class Quote:
    ts: int
    bid: float
    ask: float
    bid_size: float
    ask_size: float


class Tape:
    def __init__(self, quotes):
        self.rows = tuple(quotes)
        self.times = tuple(r.ts for r in self.rows)
        if any(
            type(q.ts) is not int
            or q.ts < 0
            or not all(
                isfinite(x) and x > 0 for x in (q.bid, q.ask, q.bid_size, q.ask_size)
            )
            or q.bid > q.ask
            for q in self.rows
        ) or any(x >= y for x, y in zip(self.times, self.times[1:])):
            raise ValueError("invalid quotes or timestamps")

    def at(self, t, age):
        if type(t) is not int or type(age) is not int or age < 0:
            raise ValueError("expected integer receipt time and nonnegative integer age")
        i = bisect_right(self.times, t) - 1
        return (
            self.rows[i]
            if i >= 0 and t - self.times[i] <= age and t <= self.times[-1]
            else None
        )

    def change(self, t, width, age):
        if type(width) is not int or width <= 0:
            raise ValueError("expected positive integer trailing width")
        a, b = self.at(t - width, age), self.at(t, age)
        if a and b:
            return (b.bid + b.ask) / (a.bid + a.ask) - 1


def _next_sample(tape, t, step, age):
    """Advance a failed comparison on its original grid."""
    for sample in (t - step, t):
        i = bisect_right(tape.times, sample)
        if not i or sample - tape.times[i - 1] > age:
            # This endpoint cannot be fresh before the next receipt.
            # The overlap bound guarantees one at or after sample.
            return t + ((tape.times[i] - sample + step - 1) // step) * step
    return t + step


def lead_lag(leader, follower, lags, *, step, max_age):
    if type(step) is not int or step <= 0 or type(max_age) is not int or max_age < 0:
        raise ValueError("invalid time grid")
    out = {}
    for lag in lags:
        if type(lag) is not int:
            raise ValueError("integer lag required")
        pairs = []
        if leader.rows and follower.rows:
            begin = max(leader.times[0], follower.times[0] - lag)
            end = min(leader.times[-1], follower.times[-1] - lag)
            t = (begin // step + 1) * step
            while t <= end:
                x = leader.change(t, step, max_age)
                if x is None:
                    t = _next_sample(leader, t, step, max_age)
                    continue
                y = follower.change(t + lag, step, max_age)
                if y is None:
                    t = _next_sample(follower, t + lag, step, max_age) - lag
                    continue
                pairs.append((x, y))
                t += step
        n = len(pairs)
        corr = None
        # A constant nonzero return can round away from its computed mean,
        # giving two flat series a spurious perfect correlation.
        if (n >= 2 and any(x != pairs[0][0] for x, _ in pairs)
                and any(y != pairs[0][1] for _, y in pairs)):
            a = sum(x for x, y in pairs) / n
            b = sum(y for x, y in pairs) / n
            scale = sqrt(
                sum((x - a) ** 2 for x, y in pairs)
                * sum((y - b) ** 2 for x, y in pairs)
            )
            if scale:
                corr = sum((x - a) * (y - b) for x, y in pairs) / scale
        out[lag] = (n, corr)
    return out


def windows(buy, sell, *, size, cost, max_age, latency=0):
    """Half-open intervals (first feasible send, first infeasible send)."""
    if (
        not isfinite(size)
        or size <= 0
        or not isfinite(cost)
        or type(max_age) is not int
        or type(latency) is not int
        or min(latency, max_age) < 0
    ):
        raise ValueError("invalid execution parameters")
    if not buy.rows or not sell.rows:
        return []
    # Decimal quote and fee boundaries are strict: e.g. binary subtraction
    # makes 100.2 - 100 appear to clear a 0.2 round-trip cost.
    fee = Fraction(str(cost))
    end = min(buy.times[-1], sell.times[-1])
    cuts = {end}
    for t in buy.times + sell.times:
        cuts.update((t, t + max_age + 1))
    result = []
    start = None
    for t in sorted(x for x in cuts if x <= end):
        b, s = buy.at(t, max_age), sell.at(t, max_age)
        if (
            t < end
            and b
            and s
            and min(b.ask_size, s.bid_size) >= size
            and Fraction(str(s.bid)) - Fraction(str(b.ask)) > fee
        ):
            if start is None:
                start = t
        elif start is not None:
            if t - latency > start:
                result.append((start, t - latency))
            start = None
    return result
