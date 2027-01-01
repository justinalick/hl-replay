"""Bracket and standalone triggers for Portfolio.

Install hooks=(tape,Triggers(tape,max_age_ns)). Order times use the first
strategy clock that sees the crossing, then ordinary simulated latency.
Market legs are IOC within 10% of trigger, rounded inward. Limit legs are
GTC. Optional group names link alternatives (first trigger wins). Children
wait for full parent execution. Canceling a partial parent kills its children.
A triggered order that another hook refuses (margin, a halt) is gone, and
results holds the reason. Quantities are fixed, without an implied reduce-only guarantee.
"""

from dataclasses import dataclass

from .portfolio import Refused, positive


@dataclass(frozen=True)
class Trigger:
    market: str
    side: str
    kind: str
    target: int
    lots: int
    limit: int = None
    group: str = None
    parent: object = None


class Triggers:
    def __init__(self, tape, max_age_ns):
        self.tape = tape
        self.age = positive(max_age_ns)
        self.waiting = {}
        self.activation = {}
        self.results = {}
        self.next_id = 0

    def arm(self, d, t):
        if (
            t.side not in ("bid", "ask")
            or t.kind not in ("stop", "take")
            or t.market not in d.observed
        ):
            raise ValueError("invalid trigger")
        positive(t.target)
        positive(t.lots)
        if t.limit is not None:
            positive(t.limit)
        if t.parent is not None and (
            t.parent not in d.orders or t.parent.market != t.market
        ):
            raise ValueError("invalid parent")
        self.next_id += 1
        self.waiting[self.next_id] = (t, d.ts_ns)
        if t.parent is None or d.states[t.parent].status == "filled":
            self.activation[self.next_id] = d.ts_ns + 1
        return self.next_id

    def cancel(self, i):
        self.waiting.pop(i)
        self.activation.pop(i, None)
        self.results[i] = "canceled"

    def on_clock(self, d):
        for i, (t, since) in list(self.waiting.items()):
            if t.parent is not None and d.states[t.parent].status in (
                "expired",
                "rejected",
                "canceled",
                "not_modified",
            ):
                self.cancel(i)
            elif t.parent is not None and d.states[t.parent].status == "filled":
                # A late report may describe a mark from before the parent fill.
                self.activation.setdefault(i, max(since + 1, d.ts_ns))
        for u in self.tape.batch:
            if u.kind != "mark" or d.ts_ns - u.effective > self.age:
                continue
            for i, (t, _) in list(self.waiting.items()):
                if (
                    i not in self.waiting
                    or u.market != t.market
                    or i not in self.activation
                    or u.effective < self.activation[i]
                ):
                    continue
                up = (t.side == "bid") == (t.kind == "stop")
                if u.value < t.target if up else u.value > t.target:
                    continue
                price = t.limit
                if price is None:
                    buy = t.side == "bid"
                    raw = t.target * (110 if buy else 90)
                    px = raw // 100 if buy else (raw + 99) // 100
                    unit = 10 ** d.decimals(t.market)[0]
                    step = min(unit, 10 ** max(0, len(str(px)) - 5))
                    price = px // step * step if buy else (px + step - 1) // step * step
                # Resolve this crossing before submit hooks can cancel
                # waiting triggers or arm a new group under the same name.
                del self.waiting[i]
                del self.activation[i]
                if t.group is not None:
                    for j, (other, _) in list(self.waiting.items()):
                        if other.group == t.group and other.market == t.market:
                            self.cancel(j)
                try:
                    self.results[i] = d.submit(
                        t.market,
                        t.side,
                        price,
                        t.lots,
                        "gtc" if t.limit else "ioc",
                        owner="trigger",
                    )
                except Refused as exc:
                    self.results[i] = f"refused: {exc}"
