from dataclasses import replace

import pytest
from hyperghost.account import Order, Reconciliation, Snapshot
from hyperghost.exposure import ShadowLimits


def cut(n):
    return Snapshot("desk", "SOL", n, 0, (("USD", 10),), (), ())


@pytest.mark.parametrize("remote", [True, False])
def test_delayed_evidence_between_good_and_failed_cuts(remote):
    limits = ShadowLimits("desk", "SOL", 5, 5)
    limits.refresh(Reconciliation(cut(1), ()))
    limits.refresh(Reconciliation(cut(3), ("gap",)))
    order = Order("b", "v", "mm", 5)
    delayed = Reconciliation(replace(cut(2), orders=(order,)), ())
    if remote:
        delayed = Reconciliation(cut(2), ("oms order",), (order,))
    with pytest.raises(ValueError, match="stale"):
        limits.refresh(delayed)
    with pytest.raises(ValueError, match="disappeared"):
        limits.refresh(Reconciliation(cut(4), ()))
    with pytest.raises(RuntimeError):
        limits.reserve("next", "mm", 5, cut=4)
    done = replace(order, remaining=0, state="canceled")
    limits.refresh(Reconciliation(replace(cut(5), orders=(done,)), ()))
    assert limits.reserve("next", "mm", 5, cut=5)


@pytest.mark.parametrize("old", [replace(cut(2), account="other"), cut(0)])
def test_foreign_or_superseded_evidence_is_excluded(old):
    limits = ShadowLimits("desk", "SOL", 5, 5)
    limits.refresh(Reconciliation(cut(1), ()))
    limits.refresh(Reconciliation(cut(3), ("gap",)))
    with pytest.raises(ValueError):
        limits.refresh(Reconciliation(old, ("gap",), (Order("b", "v", "mm", 5),)))
    limits.refresh(Reconciliation(cut(4), ()))
    assert limits.reserve("next", "mm", 5, cut=4)
