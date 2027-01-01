"""Proportional print allocations must sum to each order's integer lot counts."""

import pytest

from hyperghost.selection import _score


@pytest.mark.parametrize("model,larger", [
    ("predicted", "actual"), ("predicted", "predicted"), ("exact", "actual"),
])
def test_fragmented_order_keeps_integer_lot_totals(model, larger):
    # Each of the six prints gets one sixth of the one-lot match.
    # Interleave a second, fully matched order on the opposite side.
    order = dict(oid=1, excluded=None, actual=1, predicted=1, exact=1, sign=1)
    order[larger] = 6
    trace = dict(
        divisor=1,
        marks=[[1, 200], [1_000_001, 202]],
        orders=[order, dict(oid=2, excluded=None, actual=2, predicted=2, exact=2, sign=-1)],
    )
    for side in ("actual", "predicted"):
        prints = [[1, 1, 100, 1, i] for i in range(order[side])]
        prints.insert(1, [2, 1, 100, 2, 0])
        trace[side] = prints

    result = _score(trace, 1, "proportional", "after", model, 0)
    assert result["captured"]["lots"] == 3
    assert result["missed"]["lots"] == order["actual"] - 1
    if model == "predicted":
        assert result["sim_matched"]["lots"] == 3
        assert result["excess"]["lots"] == order["predicted"] - 1
