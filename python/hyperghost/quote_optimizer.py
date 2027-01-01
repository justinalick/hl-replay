"""Exact search over a bounded set of discrete quotes, sizes and fees.

Each option has one signed lot quantity and net trading edge per filled
lot per joint scenario. Use one group per side and price, listing size
and priority alternatives. Include fees and executable hedge costs in
edge. Priority cost is paid on placement in every scenario. The empty
book is feasible. Inventory checks cover every partial fill combination.
The optimizer does not estimate fills. Reprice interacting queues together
before interpreting the additive edge assumption.
"""

from dataclasses import dataclass
from fractions import Fraction as F
from itertools import product
from math import lcm, prod


@dataclass(frozen=True)
class Quote:
    price: int
    quantity: int
    priority: int
    fills: tuple
    edges: tuple

    def __post_init__(self):
        # Scenario generators may refill both buffers for the next quote.
        object.__setattr__(self, "fills", tuple(self.fills))
        object.__setattr__(self, "edges", tuple(self.edges))


@dataclass(frozen=True)
class Plan:
    quotes: tuple
    utility: F
    net: tuple
    inventories: tuple
    spent: int


def _score_weights(weights):
    # Multiplying all weights by the same factor preserves normalized
    # utility. Bound that factor to 16 bytes of extra bits per scenario:
    # coprime denominators can otherwise turn a linear table quadratic.
    scale = 1
    for w in weights:
        scale = lcm(scale, w.denominator)
        if scale.bit_length() > 128:
            return weights
    return tuple(w.numerator * (scale // w.denominator) for w in weights)


def optimize(groups, weights, *, position, limit, budget, penalty=0, max_plans=100000):
    weights = tuple(F(str(w)) for w in weights)
    penalty = F(str(penalty))
    if (
        any(type(v) is not int for v in (position, limit, budget, max_plans))
        or abs(position) > limit
        or budget < 0
        or penalty < 0
        or not weights
        or min(weights) < 0
        or not any(weights)
    ):
        raise ValueError("invalid risk or weights")
    options = [(None, *g) for g in groups]
    if prod(map(len, options)) > max_plans:
        raise ValueError("search space exceeds max_plans")
    levels = set()
    for group in options:
        level = None
        for q in group[1:]:
            if (
                any(type(v) is not int for v in (q.price, q.quantity, q.priority))
                or q.price <= 0
                or not q.quantity
                or q.priority < 0
                or len(q.fills) != len(weights)
                or len(q.edges) != len(weights)
                or any(
                    type(x) is not int or not 0 <= x <= abs(q.quantity) for x in q.fills
                )
                or any(type(x) is not int for x in q.edges)
            ):
                raise ValueError("invalid scenario")
            key = (q.price, q.quantity > 0)
            if (level and level != key) or key in levels:
                raise ValueError("group by unique side and price")
            level = key
        levels.add(level)
    # Compare unnormalized scores and divide only for a new winner.
    units = _score_weights(weights)
    cost, divisor = penalty.as_integer_ratio()
    denominator = sum(units) * divisor
    best = best_key = None
    for row in product(*options):
        quotes = tuple(q for q in row if q is not None)
        spent = sum(q.priority for q in quotes)
        bids = [q for q in quotes if q.quantity > 0]
        asks = [q for q in quotes if q.quantity < 0]
        if (
            spent > budget
            or position + sum(q.quantity for q in bids) > limit
            or position + sum(q.quantity for q in asks) < -limit
            or (
                bids
                and asks
                and max(x.price for x in bids) >= min(x.price for x in asks)
            )
        ):
            continue
        net = []
        inventory = []
        for i in range(len(weights)):
            net.append(sum(q.fills[i] * q.edges[i] for q in quotes) - spent)
            inventory.append(
                position
                + sum(q.fills[i] * (1 if q.quantity > 0 else -1) for q in quotes)
            )
        score = sum(
            w * (p * divisor - cost * k * k) for w, p, k in zip(units, net, inventory)
        )
        key = (score, -spent, -len(quotes))
        if best_key is None or key > best_key:
            best_key = key
            best = Plan(quotes, F(score, denominator), tuple(net), tuple(inventory), spent)
    return best
