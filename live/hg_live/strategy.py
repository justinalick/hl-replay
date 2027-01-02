"""Policies have no clock or transport. All observations are immutable."""

import re
from dataclasses import dataclass
from decimal import Decimal
from typing import Protocol


def integer(x, lo=0):
    if type(x) is not int or not lo <= x < 2**63:
        raise ValueError("integer outside range")
    return x


def units(value, places):
    # Native book prices are floats. Their shortest decimal representation
    # may use an exponent even for exact grid prices such as 0.000009.
    if type(value) is float:
        value = format(Decimal(str(value)), "f")
    if type(value) not in (str, int, float) or not re.fullmatch(
        r"-?[0-9]{1,19}(?:[.][0-9]{1,9})?", str(value)
    ):
        raise ValueError("decimal")
    # Multiplying Decimals can silently round quantities at the caller's
    # precision, even turning an off-grid fill into a valid number of lots.
    numerator, denominator = Decimal(str(value)).as_integer_ratio()
    x, remainder = divmod(numerator * 10**integer(places), denominator)
    if remainder:
        raise ValueError("off grid")
    return integer(x, -(2**63 - 1))


@dataclass(frozen=True, slots=True)
class Frame:
    market: str
    epoch: int
    height: int
    exchange_ns: int
    received_ns: int
    revision: int
    bid: int
    ask: int
    verified: int

    def __post_init__(self):
        if not self.market or self.bid >= self.ask or self.verified > self.height:
            raise ValueError("invalid frame")
        for x in (
            self.epoch,
            self.height,
            self.exchange_ns,
            self.received_ns,
            self.revision,
            self.bid,
            self.ask,
        ):
            integer(x, 1)
        integer(self.verified)


@dataclass(frozen=True, slots=True)
class State:
    position: int
    working: tuple[str, ...]
    version: int


@dataclass(frozen=True, slots=True)
class Intent:
    client: str
    lots: int
    price: int
    deadline_ns: int
    strategy: str
    kind: str = "order"

    def __post_init__(self):
        if not re.fullmatch(r"0x[0-9a-f]{32}", self.client) or not self.strategy:
            raise ValueError("identity")
        integer(self.deadline_ns, 1)
        integer(abs(self.lots), 0 if self.kind == "cancel" else 1)
        integer(self.lots, -(2**63 - 1))
        integer(self.price, 0 if self.kind == "cancel" else 1)
        if self.kind == "cancel" and (self.price or self.lots):
            raise ValueError("cancel carries risk")
        if self.kind not in ("order", "cancel"):
            raise ValueError("unknown intent")


class Policy(Protocol):
    def decide(self, frame: Frame, state: State) -> tuple[Intent, ...]: ...


def decide(policy, frame, state):
    actions = tuple(policy.decide(frame, state))
    if any(
        type(a) is not Intent or a.deadline_ns <= frame.received_ns for a in actions
    ):
        raise ValueError("invalid decision")
    if len({a.client for a in actions}) != len(actions):
        raise ValueError("duplicate client")
    return actions


def from_poll(poll, market, decimals, epoch, revision, received_ns, verified):
    """Use only the delivered block. A reset forces reseeding by the caller."""
    if (
        poll["reset"] is not False
        or poll["block"] is None
        or poll["health"]["serving"] is not True
        or poll["health"]["verified_at"] != verified
    ):
        raise ValueError("reset or idle")
    rows = poll["markets"][market]["l2"]

    def best(side):
        return units(next(p for s, p, _, _ in rows if s == side), 6 - decimals)

    return Frame(
        market,
        epoch,
        poll["block"],
        poll["block_time_ns"],
        received_ns,
        revision,
        best("bid"),
        best("ask"),
        verified,
    )


def _replay_value(count, places):
    # Native Context.submit accepts positive grid points below 9e15
    # with up to 1e-6 unit error. The float must also recover the
    # intended integer, even when two counts map to the same float.
    scale = 10**places
    value = count / scale
    if count >= 9_000_000_000_000_000 or abs(value * scale - count) > 1e-6:
        raise ValueError("order cannot be represented in replay units")
    return value


class Replay:
    """Adapter for hyperghost.NodeReplay.simulate. Inject the historical clock.

    On two-sided books, observe(ctx) consumes ctx.fills and supplies the
    frame and account state. No decision runs when either quote is missing.
    If a fill arrives on such a block, replay stops unless you pass
    Replay(policy, observe, decimals, on_unquoted_fills=account.update).
    That hook receives the original Context once for that block. Update
    the same account used by observe, since later contexts omit those fills.
    """

    def __init__(self, policy, observe, decimals, *, on_unquoted_fills=None):
        self.policy, self.observe, self.decimals = policy, observe, decimals
        self.on_unquoted_fills = on_unquoted_fills
        self.ids, self.trace = {}, []

    def on_start(self, ctx):
        self.ids.clear()
        self.trace.clear()

    def on_block(self, ctx):
        if not ctx.best_bid or not ctx.best_ask:
            if getattr(ctx, "fills", ()):
                if self.on_unquoted_fills is None:
                    raise ValueError("replay fills require on_unquoted_fills")
                self.on_unquoted_fills(ctx)
            return
        frame, state = self.observe(ctx)
        # Quiet heights may have no callback. Active heights must advance
        # even when both the exchange timestamp and the quotes are tied.
        if self.trace and frame.height <= self.trace[-1][0].height:
            raise ValueError("wrong replay frame height")
        if frame.exchange_ns != ctx.ts_ns or (frame.bid, frame.ask) != (
            units(ctx.best_bid, 6 - self.decimals),
            units(ctx.best_ask, 6 - self.decimals),
        ):
            raise ValueError("wrong replay frame")
        actions = decide(self.policy, frame, state)
        self.trace.append((frame, state, actions))
        if actions:
            # Check the whole decision before submitting its first leg.
            # Asset numbers only label wire orders, which replay never sends.
            from .gateway import Instrument

            orders = {}
            for a in actions:
                if a.kind == "order":
                    orders[a.client] = (
                        _replay_value(a.price, 6 - self.decimals),
                        _replay_value(abs(a.lots), self.decimals),
                    )
            instrument = Instrument(frame.market, 0, self.decimals, frame.revision)
            instrument.validate_decision(actions)
        # Validate the whole batch against the pre-dispatch client map.
        # A late identity error cannot undo a submit or cancel on the cursor.
        for a in actions:
            if a.kind == "cancel":
                if a.client not in self.ids:
                    raise KeyError(a.client)
            elif a.client in self.ids:
                raise ValueError("client reuse")
        for a in actions:
            if a.kind == "cancel":
                ctx.cancel(self.ids[a.client])
            else:
                self.ids[a.client] = ctx.submit(
                    "bid" if a.lots > 0 else "ask",
                    *orders[a.client],
                    "alo",
                )
