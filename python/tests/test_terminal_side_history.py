from dataclasses import replace

import pytest
from hyperghost.account import Fill, Order, Reconciliation, Snapshot
from hyperghost.withdrawal import InhibitAudit


@pytest.mark.parametrize("direction", [1, -1])
@pytest.mark.parametrize("match", [True, False])
def test_side_survives_unbound_terminal_and_repeated_clean_cuts(direction, match):
    base = Snapshot("desk", "SOL", 1, 0, (("USD", 1),), (), ())
    audit = InhibitAudit(0, Reconciliation(base, ()))
    pending = Order("c", None, "mm", 5 * direction, "pending")
    disputed = Reconciliation(replace(base, cut=2), ("oms order",), (pending,))
    assert audit.observe(1, disputed).issues
    done = replace(pending, remaining=0, state="canceled")
    for cut in (3, 4):
        empty = replace(base, cut=cut, orders=(done,))
        assert not audit.observe(cut, Reconciliation(empty, ())).issues
    hit = Fill("t", "v", direction if match else -direction)
    final = replace(base, cut=5, orders=(replace(done, oid="v"),), fills=(hit,), position=hit.lots)
    proof = audit.observe(5, Reconciliation(final, ()))
    if match:
        assert not proof.issues and proof.cleared_ns is not None
    else:
        assert proof.cleared_ns is None and proof.unresolved == ("c",)
        assert proof.working_lots is None
