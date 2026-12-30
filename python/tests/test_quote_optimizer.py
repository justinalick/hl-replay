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
