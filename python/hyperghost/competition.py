"""Run strategy callbacks against a single shared Portfolio.

All callbacks get isolated immutable views of the same market cut.
Intents are collected before dispatch. Participant order breaks ties,
rotating each timestamp by default. Shared native liquidity and margin
hooks arbitrate competition. Participants never trade with each other:
one's taker does not fill another's resting order. No participant can cancel a rival's orders.
"""

from dataclasses import dataclass
from .portfolio import Refused


@dataclass(frozen=True)
class Quote:
    market: str
    side: str
    price: int
    lots: int
    tif: str = "alo"


@dataclass(frozen=True)
class Cancel:
    key: object


@dataclass(frozen=True)
class View:
    ts_ns: int
    books: tuple
    orders: tuple
    fills: tuple
    positions: tuple


class Competition:
    def __init__(self, strategies, *, depth=5, rotate=True):
        self.players = tuple(strategies.items())
        if not self.players or any(
            not isinstance(k, str) or not k for k, _ in self.players
        ):
            raise ValueError("named participants required")
        self.depth = depth
        self.rotate = rotate
        self.round = 0
        self.results = []
        self.positions = {k: {} for k, _ in self.players}
        self._last = None

    def __call__(self, d):
        if self._last is not None and self._last >= d.ts_ns:
            raise ValueError("duplicate or reversed cut")
        self._last = d.ts_ns
        books = tuple(
            (m, d.observed[m], tuple(map(tuple, d.depth(m, self.depth))))
            for m in sorted(d.observed)
        )
        actions = []
        offset = self.round % len(self.players) if self.rotate else 0
        self.round += 1
        for name, fn in self.players[offset:] + self.players[:offset]:
            own = tuple(
                (k, r, d.states[k]) for k, r in d.open.items() if r.owner == name
            )
            fills = tuple(f for f in d.new_fills if d.orders[f.key].owner == name)
            pos = self.positions[name]
            # Settlement has no fill. Even offsetting participant positions
            # must be flattened before building the next strategy view.
            for market in d.settled_markets:
                if market in pos:
                    pos[market] = 0
            for f in fills:
                m = f.key.market
                pos[m] = pos.get(m, 0) + f.signed
            view = View(d.ts_ns, books, own, fills, tuple(sorted(pos.items())))
            for a in fn(view):
                if isinstance(a, Cancel):
                    if a.key not in d.open or d.open[a.key].owner != name:
                        raise ValueError("foreign or inactive order")
                elif not isinstance(a, Quote):
                    raise ValueError("unknown intent")
                actions.append((name, a))
        for name, a in actions:
            try:
                result = (
                    d.cancel(a.key)
                    if isinstance(a, Cancel)
                    else d.submit(a.market, a.side, a.price, a.lots, a.tif, owner=name)
                )
            except Refused as exc:
                if d.stopped:
                    raise
                result = str(exc)
            self.results.append((d.ts_ns, name, a, result))
