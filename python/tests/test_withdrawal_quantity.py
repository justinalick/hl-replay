from dataclasses import replace

import pytest
from hyperghost.account import DropCopy, Fill, Order, Snapshot
from hyperghost.withdrawal import InhibitAudit

scope = ("desk", "SOL")
cash = (("USD", 100),)
base = Snapshot(*scope, 1, 0, cash, (), ())
pending = Order("c", None, "maker", 5, "pending")
cancel = replace(pending, state="canceled", remaining=0)


def agree(j, snap):
    return j.reconcile(snap.cut, cash, snap, snap)


@pytest.mark.parametrize("sign", [1, -1])
@pytest.mark.parametrize("size", [5, 6])
def test_disputed_pending_size_limits_execution(sign, size):
    j = DropCopy(*scope, 0)
    audit = InhibitAudit(0, agree(j, base))
    local = replace(base, cut=2)
    remote = replace(local, orders=(replace(pending, remaining=5 * sign),))
    assert audit.observe(1, j.reconcile(2, cash, remote, local)).issues
    hit = Fill("t", "v", size * sign)
    done = replace(cancel, oid="v", state="filled")
    j.ingest(*scope, hit)
    j.ingest(*scope, done)
    final = replace(base, cut=3, orders=(done,), fills=(hit,), position=hit.lots)
    proof = audit.observe(2, agree(j, final))
    if size == 5:
        assert proof.cleared_ns == 2
    else:
        assert proof.cleared_ns is None and proof.unresolved == ("c",)


def test_baseline_pending_leaves_already_exclude_prior_executions():
    j = DropCopy(*scope, 0)
    bound = replace(pending, oid="v")
    first = Fill("a", "v", 2)
    for event in (bound, first):
        j.ingest(*scope, event)
    partial = replace(bound, remaining=3)
    snap = replace(base, orders=(partial,), fills=(first,), position=2)
    audit = InhibitAudit(0, agree(j, snap))
    last = Fill("b", "v", 3)
    j.ingest(*scope, last)
    done = replace(bound, state="filled", remaining=0)
    final = replace(base, cut=2, orders=(done,), fills=(first, last), position=5)
    assert audit.observe(1, agree(j, final)).cleared_ns == 1
