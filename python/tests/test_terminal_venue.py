from dataclasses import replace

import pytest
from hyperghost.account import DropCopy, Fill, Order, Snapshot
from hyperghost.exposure import ShadowLimits

scope = ("desk", "SOL")
cash = (("USD", 100),)
base = Snapshot(*scope, 1, 0, cash, (), ())
pending = Order("c", None, "maker", 5, "pending")
cancel = replace(pending, state="canceled", remaining=0)


def agree(j, snap):
    return j.reconcile(snap.cut, cash, snap, snap)


def assert_blocked(guard, report):
    try:
        guard.refresh(report)
    except ValueError:
        pass
    with pytest.raises(RuntimeError):
        guard.reserve("more", "maker", 1, cut=report.observed.cut)


@pytest.mark.parametrize("oid", ["venue-A", "venue-B"])
@pytest.mark.parametrize("compact", [True, False])
def test_limits_cannot_ignore_conflicting_remote_terminal_id(oid, compact):
    j = DropCopy(*scope, 0)
    g = ShadowLimits(*scope, 20, 20)
    g.refresh(agree(j, base))
    local = replace(base, cut=2)
    remote = replace(local, orders=(replace(cancel, oid="venue-A"),))
    disputed = j.reconcile(2, cash, remote, local)
    assert disputed.disputed_orders == remote.orders
    g.refresh(disputed)
    if compact:
        g.refresh(agree(j, replace(base, cut=3)))
    other = replace(cancel, oid=oid)
    j.ingest(*scope, other)
    report = agree(j, replace(base, cut=4, orders=(other,)))
    if oid == "venue-A":
        g.refresh(report)
        assert g.exposure().gross_working == 0
    else:
        assert_blocked(g, report)
