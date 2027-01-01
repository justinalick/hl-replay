"""Value an existing L4 order with matched, independently sampled future paths."""

from __future__ import annotations

from dataclasses import dataclass
from decimal import MAX_PREC, Context, Decimal, getcontext, localcontext
from random import Random


def _d(x):
    n = Decimal(str(x))
    if not n.is_finite():
        raise ValueError("nonfinite queue input")
    return n


@dataclass(frozen=True)
class Place:
    side: str
    price: Decimal
    size: Decimal
    ahead: Decimal
    behind: Decimal


def locate(rows, oid):
    """Consume one Live.l4 snapshot, preserving FIFO within a price level."""
    if hasattr(rows, "iter_rows"):
        rows = (
            rows.sort("side", "level", "place")
            .select("side", "px", "oid", "sz")
            .iter_rows()
        )
    seen = set()
    totals = {}
    selected = None
    zero = Decimal(0)
    exact = Context(prec=MAX_PREC)
    for side, price, key, size in rows:
        p, q = _d(price), _d(size)
        if key in seen or side not in ("bid", "ask") or min(p, q) <= 0:
            raise ValueError("invalid order")
        seen.add(key)
        level = (side, p)
        # Keep validating the whole snapshot, but only the selected
        # level can contribute size behind the order once we find it.
        if selected is not None and level != selected[0]:
            continue
        ahead = totals.get(level, zero)
        if selected is None and oid in seen:
            selected = level, q, ahead
            totals.clear()
        totals[level] = exact.add(ahead, q)
    if selected is None:
        raise ValueError("order no longer resting")
    (side, p), q, ahead = selected
    behind = exact.subtract(exact.subtract(totals[side, p], ahead), q)
    return Place(side, p, q, ahead, behind)


@dataclass(frozen=True)
class Path:
    """Conditional scenario relative to the quote. Quantities use common base units."""

    episode: str
    race_flow: object
    gap_flow: object
    later_flow: object
    mark: object
    hedge_size: object
    hedge_price: object
    cancel_ok: bool = True
    repost_ok: bool = True
    new_ahead: object = 0
    priority_ahead: object | None = None


@dataclass(frozen=True)
class Outcome:
    filled: Decimal
    hedged: Decimal
    residual: Decimal
    markout: Decimal
    hedge_adjustment: Decimal
    costs: Decimal
    net: Decimal


def compare(
    rows,
    oid,
    paths,
    *,
    tick,
    maker_ppm=0,
    hedge_ppm=0,
    priority_ppm=None,
    terminal_per_unit=0,
    minimum=30,
    draws=1000,
    seed=0,
):
    """Return paired deltas versus keep. Tick values per original quoted unit."""
    place = locate(rows, oid)
    paths = list(paths)
    tick, maker, hedge, penalty = map(
        _d, (tick, maker_ppm, hedge_ppm, terminal_per_unit)
    )
    if (
        tick <= 0
        or penalty < 0
        or type(minimum) is not int
        or minimum < 2
        or type(draws) is not int
        or draws < 100
        or any(not p.episode for p in paths)
        or len({p.episode for p in paths}) != len(paths)
    ):
        raise ValueError("invalid policy inputs or repeated episode")
    policies = ["keep", "cancel", "repost"]
    if priority_ppm is not None:
        priority_ppm = _d(priority_ppm)
        if priority_ppm < 0 or any(p.priority_ahead is None for p in paths):
            raise ValueError("priority needs measured placement in every episode")
        policies.append("priority")
    # Only divide after forming paired differences. A large common cash
    # flow can otherwise hide a smaller queue or fee difference.
    reporting = Context(prec=max(28, getcontext().prec))
    with localcontext(Context(prec=MAX_PREC)):
        return _score(
            place, paths, policies, maker, hedge, penalty, priority_ppm,
            tick, minimum, seed, draws, reporting,
        )


def _score(
    place, paths, policies, maker, hedge, penalty, priority_ppm,
    tick, minimum, seed, draws, reporting,
):
    ppm = Decimal("0.000001")
    sign = 1 if place.side == "bid" else -1
    zero = Decimal(0)
    scores = {name: [] for name in policies}
    for p in paths:
        race, gap, later, mark, capacity, new = map(
            _d,
            (p.race_flow, p.gap_flow, p.later_flow, p.mark, p.hedge_size, p.new_ahead),
        )
        if (
            min(race, gap, later, capacity, new) < 0
            or mark <= 0
            or type(p.cancel_ok) is not bool
            or type(p.repost_ok) is not bool
        ):
            raise ValueError("invalid path")
        if capacity and (p.hedge_price is None or _d(p.hedge_price) <= 0):
            raise ValueError("missing executable hedge price")
        px = _d(p.hedge_price) if capacity else mark
        # Paid placement requires a measured queue in every episode,
        # even if a failed cancel or an early fill prevents a repost.
        priority = zero if priority_ppm is None else _d(p.priority_ahead)
        if priority < 0:
            raise ValueError("impossible priority placement")
        early = min(place.size, max(zero, race - place.ahead))
        remaining = place.size - early
        # A replacement joins behind all surviving external size plus intervening adds.
        external = max(zero, place.ahead + place.behind - (race - early) - gap) + new
        for name in policies:
            paid = zero
            if name == "keep" or not p.cancel_ok:
                filled = min(place.size, max(zero, race + gap + later - place.ahead))
            elif name == "cancel" or not p.repost_ok or not remaining:
                filled = early
            else:
                ahead = external
                if name == "priority":
                    ahead = priority
                    if ahead > external:
                        raise ValueError("impossible priority placement")
                    paid = remaining * place.price * priority_ppm * ppm
                filled = early + min(remaining, max(zero, later - ahead))
            hedged = min(capacity, filled)
            residual = filled - hedged
            markout = sign * filled * (mark - place.price)
            adjustment = sign * hedged * (px - mark)
            costs = (
                paid
                + (filled * place.price * maker + hedged * px * hedge) * ppm
                + residual * penalty
            )
            scores[name].append(
                Outcome(
                    filled,
                    hedged,
                    residual,
                    markout,
                    adjustment,
                    costs,
                    markout + adjustment - costs,
                )
            )
    n = len(paths)
    result = {
        "place": place,
        "episodes": n,
        "outcomes": scores,
        "estimates": {},
        "preferred": None,
    }
    if n < minimum:
        return result
    totals = {k: sum(x.net for x in rows) for k, rows in scores.items()}
    best = max(totals, key=totals.get)
    rng = Random(seed)
    samples = {k: [] for k in policies}
    margins = []
    for _ in range(draws):
        ids = rng.choices(range(n), k=n)
        values = {k: sum(out[i].net for i in ids) for k, out in scores.items()}
        for k in policies:
            samples[k].append(values[k] - values["keep"])
        margins.append(values[best] - max(v for k, v in values.items() if k != best))
    for k in policies:
        delta = totals[k] - totals["keep"]
        ordered = sorted(samples[k])
        result["estimates"][k] = {
            "net": reporting.divide(totals[k], n),
            "delta": reporting.divide(delta, n),
            "ticks": reporting.divide(delta, n * tick * place.size),
            "interval": (
                reporting.divide(ordered[draws // 40], n),
                reporting.divide(ordered[-1 - draws // 40], n),
            ),
        }
    if sorted(margins)[draws // 40] > 0:
        result["preferred"] = best
    return result
