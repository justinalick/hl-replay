"""Reconstruct an explicit spot symbol on its native 8-decimal combined grid.

Pass checkpointed node JSON paths and the exact pair name used on the tape.
Use SpotReplay alongside a perp in Portfolio and include CashAccount as a
hook to prohibit borrowing. One CashAccount per independently funded pair.
Balances in base lots and quote atoms (1e-8), before token fees.
"""

from . import _Replay, _any_input, _paths, load_node
from .portfolio import Refused, positive


class SpotReplay(_Replay):
    _source = "spot"
    _loader = "SpotReplay"

    def __init__(
        self,
        diffs,
        fills,
        checkpoints,
        *,
        coin,
        sz_decimals,
        statuses=None,
        heights=None,
        to_block=None,
    ):
        if not coin or type(sz_decimals) is not int or not 0 <= sz_decimals <= 8:
            raise ValueError("invalid spot metadata")
        self._coin = coin
        self._unknown_is_cancel = statuses is None
        statuses = _paths(statuses)
        self._statuses_given = _any_input(statuses)
        self._session = load_node(
            _paths(diffs),
            _paths(fills),
            list(checkpoints),
            coin,
            sz_decimals,
            statuses,
            heights,
            to_block,
            spot=True,
        )


class _Reservations:
    """Only the live desk's append-only run can reuse the cached holds."""

    def __init__(self):
        self.desk = None
        self.stamp = None

    def __reduce__(self):
        # Never persist a weak reference or carry holds onto a fork.
        return _Reservations, ()


class CashAccount:
    def __init__(self, pair, base, quote):
        if any(type(x) is not int or x < 0 for x in (base, quote)):
            raise ValueError("invalid balance")
        self.pair, self.base, self.quote = pair, base, quote
        self._reservations = _Reservations()

    def _reserved(self, p, side):
        from .portfolio import Portfolio

        if not isinstance(p, Portfolio) or not any(h is self for h in p.hooks):
            return sum(
                _hold(order, order.lots - p.states[key].filled)
                for key, order in p.open.items()
                if order.market == self.pair and order.side == side
            )

        # Portfolio appends each order once. Every removal or rejection
        # increases the closed count, and on_block invalidates partial
        # fills. Otherwise only the newest open orders need a hold.
        cache = getattr(self, "_reservations", None)
        if cache is None:  # Restored account predating cached holds.
            cache = self._reservations = _Reservations()
        total = len(p.orders)
        stamp = self.pair, total - len(p.open)
        if cache.desk is None or cache.desk() is not p or stamp != cache.stamp:
            from weakref import ref

            cache.desk = ref(p)
            cache.held = {"bid": 0, "ask": 0}
            count = len(p.open)
        else:
            count = total - cache.seen
        keys = reversed(p.open)
        for _ in range(count):
            key = next(keys)
            order = p.open[key]
            if order.market == self.pair:
                remaining = order.lots - p.states[key].filled
                cache.held[order.side] += _hold(order, remaining)
        cache.stamp, cache.seen = stamp, total
        return cache.held[side]

    def before_submit(self, p, r):
        if r.market != self.pair:
            return
        if sum(p.decimals(r.market)) != 8:
            raise ValueError("expected spot grid")

        if self._reserved(p, r.side) + _hold(r, positive(r.lots)) > (
            self.quote if r.side == "bid" else self.base
        ):
            raise Refused("insufficient spot balance")

    def on_block(self, p):
        for f in p.new_fills:
            if f.key.market == self.pair:
                self._reservations = None
                self.base += f.signed
                self.quote -= f.signed * f.price


def _hold(order, lots):
    return lots * order.price if order.side == "bid" else lots
