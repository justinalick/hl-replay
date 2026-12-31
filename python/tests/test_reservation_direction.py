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


@pytest.mark.parametrize("sign", [-1, 1])
@pytest.mark.parametrize("matching", [True, False])
def test_limits_keep_side_when_cancellation_precedes_venue_id(sign, matching):
    j = DropCopy(*scope, 0)
    g = ShadowLimits(*scope, 20, 20)
    g.refresh(agree(j, base))
    assert g.reserve("c", "maker", 5 * sign, cut=1)
    j.ingest(*scope, cancel)
    g.refresh(agree(j, replace(base, cut=2, orders=(cancel,))))
    hit = Fill("t", "v", 2 * sign if matching else -2 * sign)
    final = replace(cancel, oid="v")
    j.ingest(*scope, hit)
    j.ingest(*scope, final)
    view = replace(base, cut=3, orders=(final,), fills=(hit,), position=hit.lots)
    report = agree(j, view)
    assert report.ready
    if matching:
        g.refresh(report)
        assert g.exposure().confirmed == hit.lots
    else:
        assert_blocked(g, report)
