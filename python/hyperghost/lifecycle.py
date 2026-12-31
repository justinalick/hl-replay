"""Venue events effective before matching a cut. Use as Portfolio hook.

Updates use exchange nanoseconds. A halt, grid change, delisting or
settlement withdraws affected orders, including pending instructions.
The historical tape remains unchanged. Reopen with 'open' after 'halt'.
Settlement posts the terminal cash leg and flattens the position. Supply
a Margin-compatible ledger via ledger= to book proceeds into that pool.
Start a new recording for a new listing of a settled symbol.
"""

from dataclasses import dataclass
from .portfolio import Refused, positive


@dataclass(frozen=True)
class Change:
    ts_ns: int
    market: str
    action: str
    price: int = None
    tick: int = 1
    step: int = 1


class Lifecycle:
    def __init__(self, events, *, ledger=None):
        self.events = tuple(events)
        self.ledger = ledger
        self.cursor = 0
        self.status = {}
        self.rules = {}
        self.settled = {}
        prev = -1
        state = {}
        for e in self.events:
            old = state.get(e.market, "open")
            if (
                type(e.ts_ns) is not int
                or e.ts_ns < max(0, prev)
                or e.action not in ("open", "halt", "rules", "delist", "settle")
                or old == "settle"
                or (old == "delist" and e.action != "settle")
            ):
                raise ValueError("invalid market transition")
            if e.action == "settle":
                positive(e.price)
            if e.action == "rules":
                positive(e.tick)
                positive(e.step)
            else:
                state[e.market] = e.action
            prev = e.ts_ns

    def before_match(self, d):
        while (
            self.cursor < len(self.events) and self.events[self.cursor].ts_ns <= d.ts_ns
        ):
            e = self.events[self.cursor]
            m = e.market
            if e.action != "open":
                d.withdraw_all(m)
            if e.action == "rules":
                self.rules[m] = (e.tick, e.step)
            else:
                self.status[m] = e.action
            if e.action == "settle":
                q = d.positions[m]
                proceeds = q * e.price
                if self.ledger is not None:
                    self.ledger.post(m, proceeds)
                self.settled[m] = (e.ts_ns, q, proceeds)
                d.positions[m] = 0
                d.settled_markets.add(m)
            self.cursor += 1

    def before_submit(self, d, r):
        tick, step = self.rules.get(r.market, (1, 1))
        if (
            self.status.get(r.market, "open") != "open"
            or r.price % tick
            or r.lots % step
        ):
            raise Refused("closed market or incompatible grid")
