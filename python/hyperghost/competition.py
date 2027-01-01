"""Run strategy callbacks against a single shared Portfolio.

All callbacks get isolated immutable views of the same market cut.
Each player receives its fills since its previous view, even when the
competition skips cuts or an earlier strategy interrupts a round.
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


class _Cut:
    """A game and portfolio copied separately must share this exact cut."""

    __slots__ = ()

    def __deepcopy__(self, memo):
        return self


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
        self._next_fill = 0
        self._unseen = {}
        # An owner label can also belong to a hook or another dispatcher.
        # Only keys issued by this competition grant access.
        self._owners = {}
        self._desk = None
        self._cut = None

    def __getstate__(self):
        # A copy goes on with a fork of the portfolio, so it binds to the next
        # one it is called with. Without this it would also copy the portfolio.
        return self.__dict__ | {"_desk": None}

    def __call__(self, d):
        if self._desk is not None and self._desk is not d:
            raise ValueError("competition belongs to another portfolio")
        if self._cut is not None and self._cut not in d._competition_cuts:
            raise ValueError("competition belongs to another portfolio cut")
        if self._last is not None and self._last >= d.ts_ns:
            raise ValueError("duplicate or reversed cut")
        # A strategy can fork during intent collection, before the desk
        # owns any orders about to be dispatched. Neither this fork nor a
        # copy of the unfinished game can claim the resulting orders.
        self._desk = d
        d._competition_cuts.discard(self._cut)
        self._cut = _Cut()
        try:
            self._play(d)
        finally:
            # Even a failed round may already have dispatched some orders.
            self._cut = _Cut()
            d._competition_cuts.add(self._cut)

    def _play(self, d):
        self._last = d.ts_ns
        books = tuple(
            (m, d.observed[m], tuple(map(tuple, d.depth(m, self.depth))))
            for m in sorted(d.observed)
        )
        # A strategy may act less frequently than the portfolio steps.
        # Account for every owned execution before retiring terminal keys.
        if self._owners:
            for i in range(self._next_fill, len(d.fills)):
                f = d.fills[i]
                owner = self._owners.get(f.key)
                if owner is not None:
                    self._unseen.setdefault(owner, []).append(f)
                    pos = self.positions[owner]
                    m = f.key.market
                    pos[m] = pos.get(m, 0) + f.signed
        self._next_fill = len(d.fills)
        # A skipped fill can precede settlement. Settlement is terminal,
        # and flattens offsetting participant inventories as well.
        for market in d.settled_markets:
            for pos in self.positions.values():
                if market in pos:
                    pos[market] = 0
        # Group only our keys, in submission order. Check each request
        # when building the view, as an earlier player can withdraw orders.
        orders = {}
        for key, owner in self._owners.items():
            orders.setdefault(owner, []).append(key)
        actions = []
        offset = self.round % len(self.players) if self.rotate else 0
        self.round += 1
        for name, fn in self.players[offset:] + self.players[:offset]:
            own = tuple(
                (key, request, d.states[key])
                for key in orders.get(name, ())
                if (request := d.open.get(key)) is not None
            )
            # Once this view is handed to the player, only unvisited
            # players need to retain their fills if the round aborts.
            fills = tuple(self._unseen.pop(name, ()))
            pos = self.positions[name]
            view = View(d.ts_ns, books, own, fills, tuple(sorted(pos.items())))
            for a in fn(view):
                if isinstance(a, Cancel):
                    if a.key not in d.open or self._owners.get(a.key) != name:
                        raise ValueError("foreign or inactive order")
                elif not isinstance(a, Quote):
                    raise ValueError("unknown intent")
                actions.append((name, a))
            # A callback can close over the shared desk. Check again after
            # consuming the whole iterable, including code after a yield.
            if d.stopped or d.ts_ns != self._last:
                raise RuntimeError("portfolio stopped or advanced during competition")
        # Retire keys only after delivering their terminal fills.
        self._owners = {k: owner for k, owner in self._owners.items() if k in d.open}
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
            else:
                if isinstance(a, Quote) and result in d.open:
                    self._owners[result] = name
            self.results.append((d.ts_ns, name, a, result))
