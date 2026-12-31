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


class CashAccount:
    def __init__(self, pair, base, quote):
        if any(type(x) is not int or x < 0 for x in (base, quote)):
            raise ValueError("invalid balance")
        self.pair, self.base, self.quote = pair, base, quote

    def before_submit(self, p, r):
        if r.market != self.pair:
            return
        if sum(p.decimals(r.market)) != 8:
            raise ValueError("expected spot grid")

        def hold(x, q):
            return q * x.price if x.side == "bid" else q

        reserved = sum(
            hold(x, x.lots - p.states[k].filled)
            for k, x in p.open.items()
            if x.market == r.market and x.side == r.side
        )
        if reserved + hold(r, positive(r.lots)) > (
            self.quote if r.side == "bid" else self.base
        ):
            raise Refused("insufficient spot balance")

    def on_block(self, p):
        for f in p.new_fills:
            if f.key.market == self.pair:
                self.base += f.signed
                self.quote -= f.signed * f.price
