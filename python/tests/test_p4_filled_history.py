"""A filled status needs an execution in the cumulative journal."""

import pytest

from hyperghost.account import DropCopy, Fill, Order, Snapshot
from hyperghost.exposure import ShadowLimits


@pytest.mark.parametrize("state, lots", [("filled", 0), ("filled", 3), ("filled", -3), ("canceled", 0)])
def test_first_status_cannot_release_a_reservation_on_missing_fills(state, lots):
    scope = "desk", "SOL"
    journal = DropCopy(*scope, 0)
    cash = (("USD", 100),)
    limits = ShadowLimits(*scope, 3, 3)
    start = Snapshot(*scope, 1, 0, cash, (), ())
    limits.refresh(journal.reconcile(1, cash, start, start))
    assert limits.reserve("c", "maker", lots or 3, cut=1)
    fills = (Fill("trade", "v", lots),) if lots else ()
    done = Order("c", "v", "maker", 0, state)
    for event in (*fills, done, done):
        journal.ingest(*scope, event)
    view = Snapshot(*scope, 2, lots, cash, (done,), fills)
    report = journal.reconcile(2, cash, view, view)
    limits.refresh(report)
    if state == "filled" and not lots:
        assert not report.ready
        with pytest.raises(RuntimeError):
            limits.reserve("next", "maker", 3, cut=2)
    else:
        assert report.ready
        assert limits.exposure().confirmed == lots
