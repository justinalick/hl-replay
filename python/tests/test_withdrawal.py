from dataclasses import replace

import pytest
from hyperghost.account import Fill, Order, Reconciliation, Snapshot
from hyperghost.withdrawal import InhibitAudit

bid = Order("bid", "v", "maker", 5)
start = Snapshot("a", "SOL", 1, 0, (("USD", 20),), (bid,), ())


def test_lost_cancel_partial_fill_disconnect_and_recovery():
    audit = InhibitAudit(100, Reconciliation(start, ()))
    audit.acknowledge(101)
    audit.cancel(102, "bid")
    f = Fill("t", "v", 2)
    partial = replace(
        start,
        cut=2,
        orders=(replace(bid, remaining=3, state="cancel_pending"),),
        fills=(f,),
        position=2,
    )
    result = audit.observe(105, Reconciliation(partial, ()), scheduled_cancel_ns=104)
    assert result.acknowledged_ns == 1 and result.cleared_ns is None
    assert result.working_lots == 3 and result.post_inhibit_fills == (f,)
    assert result.scheduled_cancel_due_ns == -1
    gap = audit.observe(
        107, Reconciliation(replace(partial, cut=3, orders=()), ("gap",))
    )
    assert gap.unresolved == ("bid",) and gap.flat is None and gap.working_lots is None
    done = replace(
        partial, cut=4, orders=(replace(bid, remaining=0, state="canceled"),)
    )
    proof = audit.observe(111, Reconciliation(done, ()))
    assert proof.cleared_ns == 11 and proof.working_lots == 0 and proof.flat is False
    assert proof.post_inhibit_fills == (f,) and not proof.dispositions
    assert audit.observe(112, Reconciliation(done, ())).cleared_ns is None


def test_even_success_response_requires_a_fresh_cut():
    audit = InhibitAudit(10, Reconciliation(start, ()))
    audit.cancel(11, "bid")
    audit.disposition(12, "bid", "success")
    result = audit.observe(13, Reconciliation(replace(start, cut=2), ()))
    assert (
        result.flat
        and result.cleared_ns is None
        and result.dispositions["bid"] == ((2, "success"),)
    )
    with pytest.raises(ValueError):
        audit.acknowledge(9)
    assert audit.observe(
        14, Reconciliation(replace(start, cut=3, orders=()), ())
    ).issues


def test_reconnect_cannot_use_an_older_clear_snapshot():
    audit = InhibitAudit(1, Reconciliation(start, ()))
    audit.observe(2, Reconciliation(replace(start, cut=10), ("gap",)))
    snapshot = replace(
        start, cut=9, orders=(replace(bid, remaining=0, state="canceled"),)
    )
    assert audit.observe(3, Reconciliation(snapshot, ())).cleared_ns is None


def test_an_order_sent_after_the_stop_is_reported_even_when_clear():
    audit = InhibitAudit(10, Reconciliation(replace(start, orders=()), ()))
    late = Order("late", "w", "maker", 0, "filled")
    f = Fill("t", "w", 5)
    cut = replace(start, cut=2, position=5, orders=(late,), fills=(f,))
    result = audit.observe(12, Reconciliation(cut, ()))
    assert result.cleared_ns == 2 and not result.issues
    assert result.post_inhibit_orders == (late,)


def test_disputed_new_order_cannot_disappear_on_recovery():
    empty = replace(start, orders=())
    audit = InhibitAudit(0, Reconciliation(empty, ()))
    audit.observe(2, Reconciliation(replace(start, cut=2), ("oms position",)))
    lost = audit.observe(3, Reconciliation(replace(empty, cut=3), ()))
    assert lost.cleared_ns is None and lost.unresolved == ("bid",)
    done = replace(bid, remaining=0, state="canceled")
    wrong = replace(start, cut=4, orders=(replace(done, oid="other"),))
    assert audit.observe(4, Reconciliation(wrong, ())).cleared_ns is None
    recovered = replace(start, cut=5, orders=(done,))
    proof = audit.observe(5, Reconciliation(recovered, ()))
    assert proof.cleared_ns == 5 and proof.post_inhibit_orders == (done,)


@pytest.mark.parametrize("remaining,state", [(0, "filled"), (6, "open")])
def test_a_fill_seen_on_a_disputed_cut_cannot_vanish(remaining, state):
    empty = replace(start, orders=())
    late = replace(bid, client="late", oid="late", remaining=remaining, state=state)
    hit = Fill("late-1", "late", 4)
    audit = InhibitAudit(0, Reconciliation(empty, ()))
    seen = replace(empty, cut=2, position=empty.position + 4, orders=(late,), fills=(*empty.fills, hit))
    audit.observe(2, Reconciliation(seen, ("oms position",)))
    done = late if not remaining else replace(late, remaining=0, state="canceled")
    lost = audit.observe(3, Reconciliation(replace(empty, cut=3, orders=(done,)), ()))
    assert lost.cleared_ns is None and "missing execution history" in lost.issues
    gone = audit.observe(4, Reconciliation(replace(empty, cut=4), ()))
    assert gone.cleared_ns is None and gone.unresolved == ("late",)
    proof = audit.observe(5, Reconciliation(replace(seen, cut=5, orders=(done,)), ()))
    assert proof.cleared_ns == 5 and proof.post_inhibit_fills == (hit,)
