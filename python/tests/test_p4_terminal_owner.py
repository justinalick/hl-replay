"""A disputed terminal row must not give its venue identity to another client."""

from dataclasses import replace

import pytest

from hyperghost.account import DropCopy, Order, Snapshot
from hyperghost.exposure import ShadowLimits


@pytest.mark.parametrize("state", ["open", "canceled"])
@pytest.mark.parametrize("compact", [True, False])
@pytest.mark.parametrize("reuse", [True, False])
def test_terminal_venue_ownership_survives_compaction(state, compact, reuse):
    scope = "desk", "SOL"
    journal = DropCopy(*scope, 0)
    limits = ShadowLimits(*scope, 20, 20)
    cash = (("USD", 100),)
    empty = Snapshot(*scope, 1, 0, cash, (), ())
    done = Order("old", "v", "maker", 0, "canceled")
    remote = replace(empty, orders=(done,))
    limits.refresh(journal.reconcile(1, cash, empty, remote))
    if compact:
        view = replace(empty, cut=2)
        limits.refresh(journal.reconcile(2, cash, view, view))

    order = Order("new", "v" if reuse else "other", "maker", 3 if state == "open" else 0, state)
    journal.ingest(*scope, order)
    view = replace(empty, cut=3, orders=(order,))
    report = journal.reconcile(3, cash, view, view)
    assert report.ready  # Only the venue had reported the original client.
    if reuse:
        with pytest.raises(ValueError, match="identity"):
            limits.refresh(report)
        with pytest.raises(RuntimeError, match="unknown exposure"):
            limits.reserve("more", "maker", 1, cut=3)
    else:
        limits.refresh(report)
        assert limits.reserve("more", "maker", 1, cut=3)


def test_two_disputed_clients_cannot_share_a_compacted_venue_id():
    scope = "desk", "SOL"
    journal = DropCopy(*scope, 0)
    limits = ShadowLimits(*scope, 20, 20)
    cash = (("USD", 100),)
    empty = Snapshot(*scope, 1, 0, cash, (), ())
    a, b = (Order(c, "v", "maker", 0, "canceled") for c in ("a", "b"))
    limits.refresh(journal.reconcile(1, cash, replace(empty, orders=(a,)), replace(empty, orders=(b,))))
    view = replace(empty, cut=2)
    with pytest.raises(ValueError, match="identity"):
        limits.refresh(journal.reconcile(2, cash, view, view))
