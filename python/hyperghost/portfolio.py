"""Synchronized, single-pass maker and taker simulation.

    desk = Portfolio([btc, eth], latency=2)
    while desk.step():
        if "ETH" in desk.updated and not desk.open:
            desk.submit("ETH", "bid", desk.depth("ETH")[0][0][0], 100)

Input recordings must cover the same research period. Integer exchange
ticks and lots throughout. Only markets already observed are available.
Latency counts blocks touching that market. At equal exchange times all
markets advance before the next decision. A stale quote keeps its own
timestamp. Stop at your common cutoff if one tape ends early.

Extensions can implement before_submit(desk, request), on_submit(desk,
key), on_cancel(desk, key), before_match(desk), on_block(desk), or
on_clock(desk). before_match is reserved for venue interventions such as
withdraw_all. Ordinary submits and cancels there raise Refused. on_block
runs after fills, on_clock after all accounting. Hooks run in input order.
Use on_clock to place orders. Admission is suspended during on_block
because some accounts may still hold cash spent by this cut's fills.
before_submit raises Refused to turn an order down. An on_submit hook that
sends orders must catch Refused itself: the order it was told of is placed.
An error in accounting stops the run. Use a fresh instance for each run.
"""

from __future__ import annotations
from dataclasses import dataclass
from typing import NamedTuple
from ._hyperghost import MarketCursor


class Key(NamedTuple):
    market: str
    id: int


class Request(NamedTuple):
    market: str
    side: str
    price: int
    lots: int
    tif: str
    owner: str


class State(NamedTuple):
    status: str
    filled: int
    ahead: int | None
    cancel_missed: bool
    jumped: int
    passed: int


@dataclass(frozen=True)
class Fill:
    key: Key
    ts_ns: int
    price: int
    lots: int
    liquidity: str
    signed: int


class Refused(ValueError):
    """The venue would refuse this order. The run goes on without it.

    Raise it from before_submit. Any other error there means the setup is
    wrong, and stops the run if a hook sent the order.
    """


def positive(x):
    if type(x) is not int or x <= 0:
        raise ValueError("expected a positive integer")
    return x


def _check_cash(desk, balances, pool, slack, reason):
    """Keep this approval conditional on the remaining cash until dispatch."""
    if slack < 0:
        raise Refused(reason)
    checks = getattr(desk, "_cash_checks", None)
    if checks is not None:
        checks.append((balances, pool, balances[pool], slack, reason))


class Portfolio:
    """Portfolio of reconciled NodeReplay or OxfordReplay windows.

    options maps market names to MarketCursor overrides such as latency,
    impact and integer alo_rate or taker_rate (1e-8 of notional).
    """

    def __init__(self, windows, *, latency=1, impact=True, hooks=(), options=None):
        self._books = {}
        self.hooks = tuple(hooks)
        self.ts_ns = None
        self._cut_complete = False
        self.observed = {}
        self.updated = ()
        self.orders = {}
        self.states = {}
        self.open = {}
        self._accounting = False
        self._pending_cancels = {}
        self._competition_cuts = set()
        self.fills = []
        self.new_fills = ()
        self.positions = {}
        self.settled_markets = set()
        self.stopped = False
        self._busy = False
        self._admitting = False
        for r in windows:
            m = r._coin
            if not m or m in self._books:
                raise ValueError("duplicate or empty market")
            config = dict(latency=latency, impact=impact)
            config.update((options or {}).get(m, {}))
            c = MarketCursor(r._session, **config)
            if c.peek() is None:
                raise ValueError("empty recording")
            self._books[m] = c
            self.positions[m] = 0
        if not self._books or set(options or {}) - self._books.keys():
            raise ValueError("missing market")

    def _notify(self, event, *args):
        # Orders can arrive between steps. Keep later hooks on the same
        # market cut, even if a callback submits another order.
        busy = self._busy
        self._busy = True
        try:
            for hook in self.hooks:
                f = getattr(hook, event, None)
                if f is not None:
                    f(self, *args)
                    # A hook may catch a nested submit or cancel error
                    # after it stopped the desk. Abort this dispatch too.
                    if self.stopped:
                        raise RuntimeError(f"portfolio stopped during {event}")
        finally:
            self._busy = busy

    def decimals(self, market):
        return self._books[market].decimals()

    def priority(self, market):
        """Cumulative raw placement and taking charges in ticks x lots x 1e-8."""
        return self._books[market].priority()

    def depth(self, market, n=1):
        if market not in self.observed or self.stopped:
            raise RuntimeError("market unavailable")
        return self._books[market].depth(positive(n))

    def _refresh(self, key):
        s = State(*self._books[key.market].state(key.id))
        self.states[key] = s
        if s.status not in ("pending", "resting"):
            self.open.pop(key, None)
            if s.cancel_missed or (s.status == "canceled" and not self._pending_cancels.get(key)):
                self._pending_cancels.pop(key, None)

    def _require_matched(self):
        # before_match already knows the new timestamp, but the native
        # cursor would still schedule a one-block action for that same cut.
        if not self._cut_complete and not self._accounting:
            raise Refused("cannot submit or cancel from before_match")

    def submit(self, market, side, price, lots, tif="alo", *, owner="default"):
        if market not in self.observed or self.stopped:
            raise RuntimeError("market unavailable")
        if (
            side not in ("bid", "ask")
            or tif not in ("alo", "ioc", "gtc")
            or not isinstance(owner, str)
            or not owner
        ):
            raise ValueError("invalid order")
        if self._accounting:
            raise Refused("fill accounting incomplete, submit from on_clock")
        self._require_matched()
        req = Request(market, side, positive(price), positive(lots), tif, owner)
        # A nested order could spend the same free cash after an earlier
        # hook approved this request but before it became a reservation.
        if self._admitting:
            raise Refused("recursive order admission")
        # PyO3 accepts signed ticks and unsigned lots. Reject impossible
        # replacements before a hook can cancel the existing order.
        if price >= 1 << 63 or lots >= 1 << 64:
            raise OverflowError("order exceeds native price or size range")
        self._admitting = True
        self._cash_checks = []
        try:
            self._notify("before_submit", req)
            # Later hooks may post fees or funding. Apply the net change
            # to the approved headroom without calling any hook twice.
            for balances, pool, cash, slack, reason in self._cash_checks:
                if cash - balances[pool] > slack:
                    raise Refused(reason)
        finally:
            self._cash_checks = None
            self._admitting = False
        key = Key(market, self._books[market].submit(side, price, lots, tif))
        self.orders[key] = self.open[key] = req
        self._refresh(key)
        try:
            self._notify("on_submit", key)
        except Refused as exc:
            # The caller would read this as its own order turned down.
            self.stopped = True
            raise RuntimeError("on_submit let a refusal of another order out") from exc
        except Exception:
            self.stopped = True
            raise
        return key

    def withdraw_all(self, market):
        """Venue intervention between blocks, including pending orders."""
        if self.stopped:
            raise RuntimeError("stopped")
        book = self._books[market]
        if self._accounting or self._cut_complete:
            self._notify("_before_withdrawal", market)
        book.withdraw_all()
        for key in tuple(self._pending_cancels):
            if key.market == market:
                del self._pending_cancels[key]
        for key in tuple(self.open):
            if key.market == market:
                self._refresh(key)

        # Post-match withdrawals (including Liquidator.on_clock) can be
        # the last action on a tape. Before matching, on_block will see
        # the withdrawal together with the new market observations.
        if self._accounting or self._cut_complete:
            try:
                self._notify("_after_withdrawal")
            except Exception:
                self.stopped = True
                raise

    def cancel(self, key):
        if self.stopped or key not in self.open:
            raise ValueError("order unavailable")
        self._require_matched()
        self._books[key.market].cancel(key.id)
        # A single successful cancel is final. With multiple requests
        # the first success still leaves a miss to observe.
        self._pending_cancels[key] = key in self._pending_cancels
        try:
            self._notify("on_cancel", key)
        except Exception:
            self.stopped = True
            raise

    def step(self):
        """Apply one timestamp and return True, or False at end of input."""
        if self.stopped or self._busy or self._admitting:
            raise RuntimeError("stopped or recursive step")
        self._busy = True
        try:
            times = [p[0] for c in self._books.values() if (p := c.peek()) is not None]
            if not times:
                self.new_fills = self.updated = ()
                return False
            t = min(times)
            if self.ts_ns is not None and t <= self.ts_ns:
                raise ValueError("market clock reversed")
            self._cut_complete = False
            self.ts_ns = t
            self.updated = self.new_fills = ()
            self._notify("before_match")
            updates = []
            fills = []
            for m, c in self._books.items():
                if c.peek() is None or c.peek()[0] != t:
                    continue
                updates.append(m)
                while (p := c.peek()) is not None and p[0] == t:
                    for i, px, q, kind in c.advance():
                        key = Key(m, i)
                        signed = q if self.orders[key].side == "bid" else -q
                        self.positions[m] += signed
                        fills.append(Fill(key, t, px, q, kind, signed))
                    self.observed[m] = p
            self.updated = tuple(updates)
            # Retain terminal orders only while a response can change
            # cancel_missed. Trust the native result even for repeated
            # requests and multiple market blocks in a single clock cut.
            if self._pending_cancels:
                for k in tuple(self._pending_cancels):
                    if k not in self.open and k.market in updates:
                        self._refresh(k)
            for k in tuple(self.open):
                if k.market in updates:
                    self._refresh(k)
            self.fills.extend(fills)
            self.new_fills = tuple(fills)
            self._accounting = True
            try:
                self._notify("on_block")
            finally:
                self._accounting = False
            self._cut_complete = True
            self._notify("on_clock")
            return True
        except Exception:
            self.stopped = True
            raise
        finally:
            self._busy = False

    def fork(self):
        """Copy mutable books, hooks, pending actions, queues and history.

        Native event buffers stay shared. External state captured in callbacks
        remains caller-owned. Fork between steps, before or after submitting.
        """
        from copy import deepcopy

        if self._busy or self.stopped or self._admitting:
            raise RuntimeError("fork requires a healthy block boundary")
        return deepcopy(self)

    def run(self, strategy):
        """Invoke strategy(self) once per timestamp."""
        while self.step():
            strategy(self)
        return self
