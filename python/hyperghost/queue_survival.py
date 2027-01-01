"""Landmark survival estimates conditional on current resting queue state.

Provide one historical observation per order at a fixed resting age.
Use the actual ahead size at that age and a discrete market regime
known at observation. Time to first subsequent fill competes with
cancellation. Unfinished tails are censored. Aalen-Johansen estimates
describe observed order management, not never-cancel hypothetical orders.
"""

from dataclasses import dataclass
from fractions import Fraction as F
from bisect import bisect_right


@dataclass(frozen=True)
class Sample:
    order: object
    start: int
    age: int
    ahead: int
    regime: str
    end: int
    outcome: str


@dataclass(frozen=True)
class Estimate:
    count: int
    filled: F
    canceled: F
    surviving: F
    restricted_mean_ns: F
    median_exit_ns: object


class Survival:
    def __init__(self, samples, edges=()):
        self.edges = tuple(edges)
        if tuple(sorted(set(self.edges))) != self.edges or any(
            type(x) is not int or x <= 0 for x in self.edges
        ):
            raise ValueError("invalid bin edges")
        self.groups = {}
        seen = set()
        for s in samples:
            if (
                any(
                    type(x) is not int or x < 0
                    for x in (s.start, s.end, s.age, s.ahead)
                )
                or s.age > s.start
                or s.end < s.start
                or s.outcome not in ("fill", "cancel", "censored")
                or (s.order, s.age) in seen
            ):
                raise ValueError("invalid landmark or duplicate order")
            seen.add((s.order, s.age))
            self.groups.setdefault(
                (s.age, s.regime, bisect_right(self.edges, s.ahead)), []
            ).append(s)

    def estimate(self, *, asof, age, ahead, regime, horizon, min_samples=20):
        if (
            any(
                type(x) is not int or x < 0
                for x in (asof, age, ahead, horizon, min_samples)
            )
            or not min_samples
        ):
            raise ValueError("invalid landmark request")
        data = self.groups.get((age, regime, bisect_right(self.edges, ahead)), ())
        # Include every started path. Censor outcomes still unknown at asof.
        events = {}
        n = 0
        for s in data:
            if s.start >= asof:
                continue
            n += 1
            t = min(s.end, asof) - s.start
            # Later exits belong in the risk set through the horizon,
            # but their timestamps do not need grouping or sorting.
            if t > horizon:
                continue
            counts = events.setdefault(t, [0, 0, 0])
            index = (
                2
                if s.end > asof or s.outcome == "censored"
                else int(s.outcome == "cancel")
            )
            counts[index] += 1
        if n < min_samples:
            return None
        risk = n
        live = F(1)
        fill = cancel = area = F()
        last = 0
        median = None
        for t, (f, c, z) in sorted(events.items()):
            # A pure censor changes the next denominator, not the live
            # probability. Integrate that constant stretch in one step.
            if f or c:
                area += (t - last) * live
                fill += live * f / risk
                cancel += live * c / risk
                live = 1 - fill - cancel
                if live <= F(1, 2) and median is None:
                    median = t
                last = t
            risk -= f + c + z
            if not risk and t < horizon and live:
                return None
        return Estimate(n, fill, cancel, live, area + (horizon - last) * live, median)
