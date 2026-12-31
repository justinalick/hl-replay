from dataclasses import replace

import pytest
from hyperghost.account import Fill, Order, Reconciliation, Snapshot
from hyperghost.exposure import ShadowLimits


@pytest.mark.parametrize("side", [1, -1])
@pytest.mark.parametrize("partial", [False, True])
@pytest.mark.parametrize("extra", [0, 1])
def test_reservation_bounds_cumulative_fills_and_leaves(side, partial, extra):
    limits = ShadowLimits("desk", "SOL", 20, 20)
    base = Snapshot("desk", "SOL", 1, 0, (("USD", 1),), (), ())
    limits.refresh(Reconciliation(base, ()))
    assert limits.reserve("c", "mm", 5 * side, cut=1)
    first = Fill("t", "v", 2 * side)
    if partial:
        working = Order("c", "v", "mm", 3 * side)
        seen = replace(base, cut=2, fills=(first,), orders=(working,), position=2 * side)
        limits.refresh(Reconciliation(seen, ()))
    last = Fill("u", "v", (3 + extra) * side)
    done = Order("c", "v", "mm", 0, "filled")
    final = replace(base, cut=3, orders=(done,), fills=(first, last), position=(5 + extra) * side)
    if extra:
        with pytest.raises(ValueError, match="reservation"):
            limits.refresh(Reconciliation(final, ()))
        with pytest.raises(RuntimeError):
            limits.reserve("next", "mm", 1, cut=3)
    else:
        limits.refresh(Reconciliation(final, ()))
        assert limits.reserve("next", "mm", 1, cut=3)


def test_execution_and_working_leaves_share_a_single_budget():
    limits = ShadowLimits("desk", "SOL", 20, 20)
    base = Snapshot("desk", "SOL", 1, 0, (("USD", 1),), (), ())
    limits.refresh(Reconciliation(base, ()))
    assert limits.reserve("c", "mm", 5, cut=1)
    view = replace(base, cut=2, orders=(Order("c", "v", "mm", 4),),
                   fills=(Fill("t", "v", 2),), position=2)
    with pytest.raises(ValueError, match="reservation"):
        limits.refresh(Reconciliation(view, ()))
