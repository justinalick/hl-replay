"""A disputed pending instruction can be absent from the local journal."""

from dataclasses import replace

import pytest

from hyperghost.account import DropCopy, Fill, Order, Snapshot
from hyperghost.exposure import ShadowLimits


@pytest.mark.parametrize("state", ["pending", "cancel_pending"])
@pytest.mark.parametrize("side", [-1, 1])
@pytest.mark.parametrize("extra", [0, 1])
def test_external_pending_limit_survives_cancel_and_late_binding(side, extra, state):
    scope = "desk", "SOL"
    journal = DropCopy(*scope, 0)
    limits = ShadowLimits(*scope, 100, 100)
    cash = (("USD", 100),)
    empty = Snapshot(*scope, 1, 0, cash, (), ())
    pending = Order("id", None, "mm", 5 * side, state)
    oms = replace(empty, orders=(pending,))
    limits.refresh(journal.reconcile(1, cash, oms, empty))

    canceled = replace(pending, remaining=0, state="canceled")
    journal.ingest(*scope, canceled)
    view = replace(empty, cut=2, orders=(canceled,))
    limits.refresh(journal.reconcile(2, cash, view, view))

    fills = (Fill("a", "v", side * 3), Fill("b", "v", side * (2 + extra)))
    bound = replace(canceled, oid="v")
    for event in (*fills, bound):
        journal.ingest(*scope, event)
    view = replace(view, cut=3, orders=(bound,), fills=fills, position=side * (5 + extra))
    report = journal.reconcile(3, cash, view, view)
    assert report.ready
    if extra:
        with pytest.raises(ValueError, match="exceeds"):
            limits.refresh(report)
        with pytest.raises(RuntimeError, match="unknown"):
            limits.exposure()
    else:
        limits.refresh(report)
        assert limits.exposure().confirmed == 5 * side
