"""Replay point-in-time linear baskets, calendar spreads and curves.

Pass a time-ordered stream of Definition and Quote records to replay().
All clocks are receipt nanoseconds. Definitions must be ordered by
activation (later of receipt and effective). For constant maturity use
roll() each day. Negative coefficients sell a leg to buy the basket.
Use common price units and fold contract multipliers and DV01 weights
into coefficients. Prices for one composite unit at the touch only.
"""

from dataclasses import dataclass
from fractions import Fraction as F
from .basis import weights


@dataclass(frozen=True)
class Definition:
    received: int
    effective: int
    legs: tuple


@dataclass(frozen=True)
class Quote:
    received: int
    market: str
    bid: object
    ask: object
    bid_size: int
    ask_size: int


@dataclass(frozen=True)
class Basket:
    ts_ns: int
    legs: tuple
    bid: object = None
    ask: object = None
    bid_capacity: int = 0
    ask_capacity: int = 0
    missing: tuple = ()


def roll(received, effective, expiries, target):
    return Definition(received, effective, tuple(weights(expiries, target).items()))


def replay(stream, max_age_ns):
    if type(max_age_ns) is not int or max_age_ns < 0:
        raise ValueError("invalid age")
    books = {}
    legs = ()
    last = -1
    for item in stream:
        now = item.received
        if type(now) is not int or now < max(0, last):
            raise ValueError("reversed receipt")
        if isinstance(item, Definition):
            if type(item.effective) is not int or item.effective < 0:
                raise ValueError("invalid activation")
            now = max(now, item.effective)
            legs = tuple((m, F(str(w))) for m, w in item.legs)
            if (
                not legs
                or len(dict(legs)) != len(legs)
                or any(not m or not w for m, w in legs)
            ):
                raise ValueError("invalid basket")
        elif isinstance(item, Quote):
            b, a = F(str(item.bid)), F(str(item.ask))
            if b > a or any(
                type(s) is not int or s < 0 for s in (item.bid_size, item.ask_size)
            ):
                raise ValueError("bad quote")
            books[item.market] = (now, (b, a), (item.bid_size, item.ask_size))
        else:
            raise ValueError("unknown event")
        last = now
        if not legs:
            continue
        missing = tuple(
            m for m, w in legs if m not in books or now - books[m][0] > max_age_ns
        )
        if missing:
            yield Basket(now, legs, missing=missing)
            continue

        def price(buy):
            px = F(0)
            caps = []
            for m, w in legs:
                _, prices, sizes = books[m]
                side = int(buy == (w > 0))
                px += prices[side] * w
                caps.append(sizes[side] // abs(w))
            return px, min(caps)

        bid, bc = price(False)
        ask, ac = price(True)
        yield Basket(now, legs, bid, ask, bc, ac)
