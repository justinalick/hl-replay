from fractions import Fraction

import pytest
from hyperghost.quote_optimizer import optimize, Quote


def test_budget_unfilled_fees_and_worst_case_exposure():
    b = Quote(100, 2, 3, (2, 0), (6, 0))
    a = Quote(101, -1, 0, (1, 1), (1, 1))
    k = dict(position=0, limit=2, budget=3)
    p = optimize([[b], [a]], [1, 1], **k)
    assert p.net == (10, -2) and p.utility == 4 and p.spent == 3
    assert optimize([[b], [a]], [1, 1], position=1, limit=2, budget=3).quotes == (a,)
    assert optimize([[b]], [1, 1], penalty=10, **k).quotes == ()
    with pytest.raises(ValueError):
        optimize([[b]] * 10, [1, 1], max_plans=20, **k)


def test_no_crossed_quotes():
    b = Quote(102, 1, 0, (1,), (6,))
    a = Quote(101, -1, 0, (1,), (3,))
    assert optimize([[a], [b]], [1], position=0, limit=2, budget=0).quotes == (b,)


def test_fractional_weights_and_penalty_preserve_exact_normalized_utility():
    bid = Quote(100, 1, 1, (1, 1, 0), (5, 100, 0))
    plan = optimize(
        [[bid]], ["1/3", 0, "1/2"], position=1, limit=3, budget=1, penalty="1/4"
    )
    assert plan.quotes == (bid,)
    assert plan.utility == Fraction(9, 20)
    assert plan.net == (4, 99, -1)
    assert plan.inventories == (2, 2, 1)


def test_reused_scenario_buffers_cannot_change_the_winning_quote():
    fills, edges = [1, 0], [12, 0]

    def alternatives():
        yield Quote(100, 1, 0, fills, edges)
        fills[:] = [0, 1]
        edges[:] = [0, 2]
        yield Quote(100, 2, 0, fills, edges)

    plan = optimize([alternatives()], [1, 1], position=0, limit=2, budget=0)
    assert plan.net == (12, 0)
    assert plan.inventories == (1, 0)
    fills.clear()
    edges.clear()
    assert plan.quotes == (Quote(100, 1, 0, (1, 0), (12, 0)),)
