"""Executable HIP-3 basis for a linear, weighted basket. Desk-supplied inputs."""

from __future__ import annotations

from dataclasses import dataclass
from datetime import date, datetime, timezone
from fractions import Fraction
from math import lcm


def _q(x):
    return Fraction(str(x))


def _positive(x):
    value = _q(x)
    if value <= 0:
        raise ValueError("expected positive price or multiplier")
    return value


def _utc(t):
    if not isinstance(t, datetime) or t.utcoffset() is None:
        raise ValueError("timezone-aware timestamps required")
    return t.astimezone(timezone.utc)  # noqa: UP017


def weights(expiries, target):
    """Interpolate an explicit target date between adjacent dated contracts."""
    if (
        type(target) is not date
        or not expiries
        or any(type(d) is not date for d in expiries.values())
        or len(set(expiries.values())) != len(expiries)
    ):
        raise ValueError("need distinct expiry dates")
    schedule = sorted((d, k) for k, d in expiries.items())
    if target < schedule[0][0]:
        raise ValueError("target outside the curve")
    for i, (end, name) in enumerate(schedule):
        if end == target:
            return {name: Fraction(1)}
        if end > target and i:
            begin, prior = schedule[i - 1]
            w = Fraction((target - begin).days, (end - begin).days)
            return {prior: 1 - w, name: w}
    raise ValueError("target outside the curve")


@dataclass(frozen=True)
class Price:
    value: object
    received: datetime

    def __post_init__(self):
        _positive(self.value)
        _utc(self.received)


@dataclass(frozen=True)
class Book:
    """Full displayed ladders of (price, contracts). FX is reporting per local."""

    bids: tuple
    asks: tuple
    received: datetime
    multiplier: object
    currency: str
    sessions: tuple
    fee_ppm: object = 0
    per_contract: object = 0

    def __post_init__(self):
        _utc(self.received)
        # A receipt fixes the ladders and calendar together. Copy each
        # pair too, since adapters can reuse and overwrite individual rows.
        for name in ("bids", "asks", "sessions"):
            object.__setattr__(self, name, tuple(tuple(row) for row in getattr(self, name)))
        _positive(self.multiplier)
        if (
            not self.currency
            or _q(self.per_contract) < 0
            or not 0 <= _q(self.fee_ppm) < 1000000
        ):
            raise ValueError("invalid execution costs")
        for levels, sign in ((self.bids, -1), (self.asks, 1)):
            prev = None
            for px, qty in levels:
                p = _positive(px)
                if (
                    type(qty) is not int
                    or qty <= 0
                    or (prev is not None and (p - prev) * sign <= 0)
                ):
                    raise ValueError(
                        "expected best-first levels with positive contract counts"
                    )
                prev = p
        if self.asks and self.bids and _q(self.bids[0][0]) >= _q(self.asks[0][0]):
            raise ValueError("crossed book")
        for a, b in self.sessions:
            if _utc(a) >= _utc(b):
                raise ValueError("invalid session")

    def is_open(self, now):
        return any(_utc(a) <= _utc(now) < _utc(b) for a, b in self.sessions)

    def ladder(self, buy):
        return self.asks if buy else self.bids

    def proceeds(self, buy, contracts, fx):
        """Signed reference notional less fees, not a futures cash transfer."""
        if type(contracts) is not int or contracts < 0:
            raise ValueError("expected a nonnegative integer number of contracts")
        amount = Fraction()
        remaining = contracts
        for px, qty in self.ladder(buy):
            take = min(qty, remaining)
            amount += _q(px) * take * _q(self.multiplier)
            remaining -= take
            if not remaining:
                break
        if remaining:
            raise ValueError("insufficient displayed depth")
        fees = amount * _q(self.fee_ppm) / 1000000 + contracts * _q(self.per_contract)
        fx = _positive(fx)
        return ((-amount if buy else amount) - fees) * fx, fees * fx


def _basket(mix):
    w = {k: _positive(v) for k, v in mix.items()}
    if sum(w.values()) != 1:
        raise ValueError("weights must sum to one")
    return w


def linked_change(previous_mix, previous, current):
    """Price change holding yesterday's weights through the rebalance."""
    w = _basket(previous_mix)
    if not w.keys() <= previous.keys() or not w.keys() <= current.keys():
        return None
    return sum(
        v * (_positive(current[k]) - _positive(previous[k])) for k, v in w.items()
    )


def monitor(
    now,
    ttl,
    perp,
    mark,
    oracle,
    mix,
    contracts,
    fx,
    sizes,
    *,
    reporting="USD",
    cost_per_lot=0,
):
    """One as-of evaluation. Times must already account for source staleness."""
    if perp is None:
        raise ValueError("need the perp's Book, with empty sides if none is shown")
    now = _utc(now)
    sizes = tuple(sizes)
    w = _basket(mix)
    if (
        ttl.total_seconds() < 0
        or not sizes
        or any(type(n) is not int or n <= 0 for n in sizes)
        or _q(cost_per_lot) < 0
    ):
        raise ValueError("invalid budget or size")
    reasons = []

    def valid(name, x):
        if x is None:
            reasons.append("missing:" + name)
        elif _utc(x.received) > now:
            reasons.append("future:" + name)
        elif now - _utc(x.received) > ttl:
            reasons.append("stale:" + name)
        else:
            return True
        return False

    def rate(ccy):
        if ccy == reporting:
            return Fraction(1)
        value = fx.get(ccy)
        return _q(value.value) if valid("fx:" + ccy, value) else None

    rates = {}
    ratios = {}
    mids = {}
    unit = _positive(perp.multiplier)
    current_perp = valid("perp", perp)
    if not perp.is_open(now):
        reasons.append("closed:perp")
    rp = rate(perp.currency)
    for k, weight in w.items():
        leg = contracts.get(k)
        usable = valid(k, leg)
        if not usable:
            continue
        if not leg.is_open(now):
            reasons.append("closed:" + k)
        ratios[k] = weight * unit / _positive(leg.multiplier)
        rates[k] = rate(leg.currency)
        if not leg.bids or not leg.asks:
            reasons.append("one_sided:" + k)
        elif rates[k] is not None:
            mids[k] = (_q(leg.bids[0][0]) + _q(leg.asks[0][0])) * rates[k] / 2
    fair = sum(w[k] * mids[k] for k in w) if len(mids) == len(w) else None
    result = {
        "asof": now,
        "reporting": reporting,
        "weights": w,
        "leg_mids": mids,
        "fair": fair,
        "multipliers": {k: contracts[k].multiplier for k in ratios},
        "rows": [],
    }
    for field, price in (("mark", mark), ("oracle", oracle)):
        converted = (
            _q(price.value) * rp if valid(field, price) and rp is not None else None
        )
        result[field] = converted
        result[field + "_basis"] = (
            converted - fair if converted is not None and fair is not None else None
        )
    for name, ladder in (("bid", perp.bids), ("ask", perp.asks)):
        result[name] = (
            _q(ladder[0][0]) * rp
            if ladder and rp is not None and current_perp
            else None
        )
    result["reasons"] = tuple(dict.fromkeys(reasons))
    bundle = (
        lcm(*(r.denominator for r in ratios.values()))
        if len(ratios) == len(w)
        else None
    )
    result["bundle"] = bundle
    for buy in (True, False):
        depth = sum(q for _, q in perp.ladder(buy))
        if not reasons:
            for k, r in ratios.items():
                depth = min(depth, sum(q for _, q in contracts[k].ladder(not buy)) // r)
        for requested in sizes:
            size = 0 if reasons else min(depth, requested) // bundle * bundle
            flags = list(result["reasons"])
            if not reasons:
                if depth < requested:
                    flags.append("depth")
                if min(requested, depth) % bundle:
                    flags.append("rounding")
            row = {
                "direction": "long_perp" if buy else "short_perp",
                "requested": requested,
                "size": size,
                "residual": requested - size,
                "contracts": {},
                "edge": None,
                "fees": None,
                "edge_bps": None,
                "reasons": tuple(flags),
            }
            if size:
                signed, fees = perp.proceeds(buy, size, rp)
                for k, r in ratios.items():
                    lots = int(size * r)
                    row["contracts"][k] = -lots if buy else lots
                    value, cost = contracts[k].proceeds(not buy, lots, rates[k])
                    signed += value
                    fees += cost
                edge = signed - _q(cost_per_lot) * size
                row.update(
                    edge=edge, fees=fees, edge_bps=10000 * edge / (unit * size * fair)
                )
            result["rows"].append(row)
    return result
