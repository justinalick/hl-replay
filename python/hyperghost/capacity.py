"""Fixed-flow capacity frontiers with a shared desk budget per holdout session."""

from __future__ import annotations

from collections import Counter
from dataclasses import dataclass
from decimal import MAX_PREC, Context, Decimal, getcontext
from functools import reduce
from random import Random


def _money(value):
    x = Decimal(str(value))
    if not x.is_finite():
        raise ValueError("nonfinite cash input")
    return x


def _units(x):
    if type(x) is not int or x < 0:
        raise ValueError("invalid units")
    return x


@dataclass(frozen=True)
class Pool:
    """One finite allocation of external liquidity, identified by its tape key."""

    kind: str
    side: str
    units: int
    price: object

    def __post_init__(self):
        if (
            self.kind not in ("maker", "taker", "hedge")
            or self.side not in ("buy", "sell")
            or _money(self.price) <= 0
        ):
            raise ValueError("invalid liquidity pool")
        _units(self.units)


@dataclass(frozen=True)
class Intent:
    strategy: str
    at_ns: int
    priority: int
    pool: str
    lots: int
    hedge: str | None = None
    fee_per_lot: object = 0
    action_cost: object = 0


@dataclass(frozen=True)
class Day:
    session: str
    pools: dict[str, Pool]
    intents: tuple[Intent, ...]
    actions: int
    position_limit: int
    exit_bid: object
    exit_ask: object

    def __post_init__(self):
        # Validate the same tape every scenario will replay, even if a
        # loader supplied a generator or reuses its pool dictionary.
        object.__setattr__(self, "intents", tuple(self.intents))
        object.__setattr__(self, "pools", dict(self.pools))
        _units(self.actions)
        _units(self.position_limit)
        if not self.session or not 0 < _money(self.exit_bid) <= _money(self.exit_ask):
            raise ValueError("invalid session or exit")
        seen = set()
        for i in self.intents:
            order = (_units(i.at_ns), _units(i.priority), i.strategy)
            if (
                not i.strategy
                or order in seen
                or not _units(i.lots)
                or _money(i.action_cost) < 0
            ):
                raise ValueError("invalid or ambiguous intent")
            seen.add(order)
            _money(i.fee_per_lot)
            p = self.pools[i.pool]
            if p.kind == "hedge":
                raise ValueError("primary must be maker or taker")
            if i.hedge is not None:
                h = self.pools[i.hedge]
                if h.kind != "hedge" or h.side == p.side:
                    raise ValueError("expected an opposing hedge")


def replay(day, scale, *, omit=(), retained_ppm=1000000):
    """Reserve all required hedge units before allocating any hedged fill."""
    if not _units(scale) or _units(retained_ppm) > 1000000:
        raise ValueError("invalid scale or retention")
    if isinstance(omit, str):
        # `in` on a string matches pieces of it: "ab" would also drop "a".
        raise ValueError("omit takes a collection of strategy names")
    omit = frozenset(omit)
    left = {k: p.units * retained_ppm // 1000000 for k, p in day.pools.items()}
    exact = Context(prec=MAX_PREC)
    cash = Decimal(0)
    position = peak = used = 0
    fills = Counter()
    blocked = Counter()
    for i in sorted(day.intents, key=lambda x: (x.at_ns, x.priority, x.strategy)):
        if i.strategy in omit:
            continue
        p = day.pools[i.pool]
        sign = 1 if p.side == "buy" else -1
        requested = i.lots * scale
        messages = 1 + int(i.hedge is not None)
        if used + messages > day.actions:
            blocked["actions"] += requested
            continue
        used += messages
        cash = exact.subtract(cash, _money(i.action_cost))
        limits = {
            p.kind: left[i.pool],
            "inventory": day.position_limit - sign * position,
        }
        if i.hedge is not None:
            limits["hedge"] = left[i.hedge]
        count = min(requested, *limits.values())
        for reason, bound in limits.items():
            if bound == count and count < requested:
                blocked[reason] += requested - count
        if not count:
            continue
        left[i.pool] -= count
        fills[i.strategy] += count
        position += sign * count
        peak = max(peak, abs(position))
        cash = exact.subtract(cash, exact.multiply(sign * count, _money(p.price)))
        cash = exact.subtract(cash, exact.multiply(count, _money(i.fee_per_lot)))
        if i.hedge is not None:
            left[i.hedge] -= count
            hedge = exact.multiply(count * sign, _money(day.pools[i.hedge].price))
            cash = exact.add(cash, hedge)
            position -= sign * count
    exit_value = exact.multiply(
        position, _money(day.exit_bid if position >= 0 else day.exit_ask)
    )
    return {
        "net": exact.add(cash, exit_value),
        "position": position,
        "exit_value": exit_value,
        "peak": peak,
        "actions": used,
        "fills": dict(fills),
        "limited": dict(blocked),
        "remaining": left,
    }


def frontier(days, scales, *, retained_ppm=1000000, minimum=20, draws=1000, seed=0):
    """Paired daily net contribution and crowding. Input days must be held out."""
    days = list(days)
    scales = list(scales)
    if (
        not days
        or len({d.session for d in days}) != len(days)
        or not scales
        or scales != sorted(set(scales))
        or _units(minimum) < 2
        or _units(draws) < 100
    ):
        raise ValueError("need independent sessions and increasing positive scales")
    names = sorted({i.strategy for day in days for i in day.intents})
    if not names:
        raise ValueError("empty strategy set")
    n = len(days)

    # Subtract paired sessions and aggregate exactly. Only the final
    # average can have a non-terminating decimal expansion.
    exact = Context(prec=MAX_PREC)
    reporting = Context(prec=max(28, getcontext().prec))

    def average(values):
        return reporting.divide(reduce(exact.add, values, Decimal(0)), n)

    def estimate(series):
        mean = average(series)
        interval = None
        if n >= minimum:
            rng = Random(seed)
            values = sorted(average(rng.choices(series, k=n)) for _ in range(draws))
            interval = values[draws // 40], values[-1 - draws // 40]
        return {"mean": mean, "interval": interval}

    previous = [Decimal(0)] * n
    out = []
    for scale in scales:

        def scenario(omit=(), size=scale):
            return [replay(d, size, omit=omit, retained_ppm=retained_ppm) for d in days]

        desk = scenario()
        total = [r["net"] for r in desk]
        marginal = [exact.subtract(a, b) for a, b in zip(total, previous)]
        alone = [Decimal(0)] * n
        contributions = {}
        for name in names:
            solo = scenario(set(names) - {name})
            removed = scenario({name})
            alone = [exact.add(x, r["net"]) for x, r in zip(alone, solo)]
            contributions[name] = estimate(
                [exact.subtract(x, r["net"]) for x, r in zip(total, removed)]
            )
        out.append(
            {
                "scale": scale,
                "net": estimate(total),
                "increment": estimate(marginal),
                "standalone": estimate(alone),
                "crowding": estimate(
                    [exact.subtract(a, b) for a, b in zip(alone, total)]
                ),
                "contribution": contributions,
                "sessions": {d.session: r for d, r in zip(days, desk)},
            }
        )
        previous = total
    return out
