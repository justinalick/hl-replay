from dataclasses import replace

import pytest
from hyperghost.account import DropCopy, Fill, Order, Reconciliation, Snapshot
from hyperghost.withdrawal import InhibitAudit

bid = Order("bid", "v", "maker", 5)
start = Snapshot("a", "SOL", 1, 0, (("USD", 20),), (bid,), ())


@pytest.mark.parametrize("remote", [True, False])
def test_revised_baseline_cannot_lose_an_order(remote):
    empty = replace(start, orders=())
    audit = InhibitAudit(0, Reconciliation(empty, ()))
    revised = Reconciliation(start, ())
    if remote:
        revised = Reconciliation(empty, ("oms order",), (bid,))
    assert "stale cut" in audit.observe(1, revised).issues
    missing = audit.observe(2, Reconciliation(replace(empty, cut=2), ()))
    assert missing.cleared_ns is None and missing.unresolved == ("bid",)
    done = replace(bid, remaining=0, state="canceled")
    resolved = replace(start, cut=3, orders=(done,))
    assert audit.observe(3, Reconciliation(resolved, ())).cleared_ns == 3


def test_revised_clear_cut_cannot_lose_a_fill():
    empty = replace(start, orders=())
    audit = InhibitAudit(0, Reconciliation(empty, ()))
    clear = replace(empty, cut=2)
    assert audit.observe(1, Reconciliation(clear, ())).cleared_ns == 1
    hit = Fill("t", "v", 5)
    revised = Reconciliation(clear, ("venue fill",), (), (hit,))
    assert audit.observe(2, revised).cleared_ns is None
    missing = audit.observe(3, Reconciliation(replace(empty, cut=3), ()))
    assert "missing execution history" in missing.issues and missing.cleared_ns is None
    done = replace(bid, remaining=0, state="filled")
    resolved = replace(start, cut=4, position=5, orders=(done,), fills=(hit,))
    assert audit.observe(4, Reconciliation(resolved, ())).cleared_ns == 4


def test_rejected_events_leave_no_withdrawal_evidence():
    audit = InhibitAudit(10, Reconciliation(start, ()))
    audit.cancel(11, "bid")
    with pytest.raises(ValueError, match="clock reversal"):
        audit.cancel(10, "ghost")
    with pytest.raises(ValueError, match="unmatched"):
        audit.disposition(12, "ghost", "success")
    with pytest.raises(ValueError, match="clock reversal"):
        audit.disposition(10, "bid", "success")
    with pytest.raises(ValueError, match="identifier"):
        audit.cancel(100, " ")
    with pytest.raises(ValueError, match="integer"):
        audit.observe(100, Reconciliation(start, ()), scheduled_cancel_ns=1.5)
    with pytest.raises(ValueError, match="wrong account"):
        audit.observe(100, Reconciliation(replace(start, account="other"), ()))
    done = replace(bid, remaining=0, state="canceled")
    snapshot = replace(start, cut=2, orders=(done,))
    proof = audit.observe(12, Reconciliation(snapshot, ()))
    assert proof.submitted_ns == {"bid": (1,)} and not proof.dispositions
    assert proof.cleared_ns == 2 and not proof.unresolved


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


@pytest.mark.parametrize("swap", [False, True])
@pytest.mark.parametrize("other_leaves, clears", [(None, True), (5, True), (4, False)])
@pytest.mark.parametrize("state", ["pending", "cancel_pending"])
def test_remote_pending_leaves_use_their_own_executions(swap, other_leaves, clears, state):
    scope = (start.account, start.market)
    journal = DropCopy(*scope, 0)
    empty = replace(start, orders=())
    audit = InhibitAudit(0, journal.reconcile(1, start.balances, empty, empty))
    first = Fill("first", "v", 3)
    pending = replace(bid, state=state, remaining=2)
    partial = replace(start, cut=2, orders=(pending,), fills=(first,), position=3)
    other = replace(empty, cut=2)
    if other_leaves is not None:
        other = replace(other, orders=(replace(pending, remaining=other_leaves),))
    sources = (other, partial) if swap else (partial, other)
    assert audit.observe(2, journal.reconcile(2, start.balances, *sources)).issues

    last = Fill("last", "v", 2)
    done = replace(bid, remaining=0, state="filled")
    for event in (first, last, done):
        journal.ingest(*scope, event)
    final = replace(start, cut=3, orders=(done,), fills=(first, last), position=5)
    proof = audit.observe(3, journal.reconcile(3, start.balances, final, final))
    if clears:
        assert proof.cleared_ns == 3 and not proof.issues
    else:
        assert proof.cleared_ns is None and "pending quantity exceeded" in proof.issues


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


@pytest.mark.parametrize("source", ["venue", "oms"])
def test_remote_only_order_cannot_disappear_from_drop_copy(source):
    scope = (start.account, start.market)
    journal = DropCopy(*scope, start.position)
    empty = replace(start, orders=())
    audit = InhibitAudit(0, journal.reconcile(1, start.balances, empty, empty))
    remote = replace(start, cut=2)
    local = replace(empty, cut=2)
    cuts = (local, remote) if source == "venue" else (remote, local)
    disputed = audit.observe(2, journal.reconcile(2, start.balances, *cuts))
    assert disputed.unresolved == ("bid",)
    absent = replace(empty, cut=3)
    lost = audit.observe(3, journal.reconcile(3, start.balances, absent, absent))
    assert lost.cleared_ns is None and "missing order history" in lost.issues

    done = replace(bid, remaining=0, state="canceled")
    journal.ingest(*scope, done)
    proof = replace(start, cut=4, orders=(done,))
    result = audit.observe(4, journal.reconcile(4, start.balances, proof, proof))
    assert result.cleared_ns == 4 and result.post_inhibit_orders == (done,)


@pytest.mark.parametrize("source", ["venue", "oms"])
def test_remote_only_execution_must_be_recovered_before_clearance(source):
    scope = (start.account, start.market)
    journal = DropCopy(*scope, start.position)
    journal.ingest(*scope, bid)
    audit = InhibitAudit(0, journal.reconcile(1, start.balances, start, start))
    fill = Fill("trade", "v", 2)
    remote = replace(
        start, cut=2, orders=(replace(bid, remaining=3),), fills=(fill,), position=2
    )
    local = replace(start, cut=2)
    cuts = (local, remote) if source == "venue" else (remote, local)
    audit.observe(2, journal.reconcile(2, start.balances, *cuts))
    done = replace(bid, remaining=0, state="canceled")
    journal.ingest(*scope, done)
    absent = replace(start, cut=3, orders=(done,))
    lost = audit.observe(3, journal.reconcile(3, start.balances, absent, absent))
    assert lost.cleared_ns is None and "missing execution history" in lost.issues

    rebuilt = DropCopy(*scope, start.position)
    for event in (bid, fill, done):
        rebuilt.ingest(*scope, event)
    proof = replace(remote, cut=4, orders=(done,))
    result = audit.observe(4, rebuilt.reconcile(4, start.balances, proof, proof))
    assert result.cleared_ns == 4 and result.post_inhibit_fills == (fill,)


@pytest.mark.parametrize("oms_lots, venue_lots", [(5, 7), (7, 5)])
@pytest.mark.parametrize("filled", [5, 7])
@pytest.mark.parametrize("state", ["pending", "cancel_pending"])
def test_disputed_pending_limits_must_all_hold(oms_lots, venue_lots, filled, state):
    scope = (start.account, start.market)
    journal = DropCopy(*scope, 0)
    empty = replace(start, orders=())
    audit = InhibitAudit(0, journal.reconcile(1, start.balances, empty, empty))
    pending = replace(bid, oid=None, state=state, remaining=oms_lots)
    oms = replace(start, cut=2, orders=(pending,))
    venue = replace(oms, orders=(replace(pending, remaining=venue_lots),))
    assert audit.observe(2, journal.reconcile(2, start.balances, oms, venue)).issues

    hit = Fill("t", "v", filled)
    done = replace(bid, remaining=0, state="filled")
    for event in (hit, done):
        journal.ingest(*scope, event)
    final = replace(start, cut=3, orders=(done,), fills=(hit,), position=filled)
    proof = audit.observe(3, journal.reconcile(3, start.balances, final, final))
    if filled == 5:
        assert proof.cleared_ns == 3
    else:
        assert proof.cleared_ns is None and proof.unresolved == ("bid",)
        assert "pending quantity exceeded" in proof.issues


def test_unrelated_remote_snapshot_does_not_add_order_history():
    journal = DropCopy(start.account, start.market, start.position)
    empty = replace(start, orders=())
    audit = InhibitAudit(0, journal.reconcile(1, start.balances, empty, empty))
    other = replace(start, cut=2, account="other")
    local = replace(empty, cut=2)
    assert audit.observe(2, journal.reconcile(2, start.balances, local, other)).issues
    clean = replace(empty, cut=3)
    proof = audit.observe(3, journal.reconcile(3, start.balances, clean, clean))
    assert proof.cleared_ns == 3 and not proof.post_inhibit_orders


def test_disputed_evidence_cannot_be_marked_ready_without_reconciliation():
    with pytest.raises(ValueError, match="disputed"):
        Reconciliation(start, (), disputed_orders=(bid,))


@pytest.mark.parametrize("source", ["venue", "oms"])
def test_same_client_two_venue_ids_require_verified_rebuild(source):
    scope = (start.account, start.market)
    journal = DropCopy(*scope, start.position)
    empty = replace(start, orders=())
    audit = InhibitAudit(0, journal.reconcile(1, start.balances, empty, empty))
    done = replace(bid, remaining=0, state="canceled")
    journal.ingest(*scope, done)
    local = replace(start, cut=2, orders=(done,))
    remote = replace(start, cut=2, orders=(replace(bid, oid="other"),))
    cuts = (local, remote) if source == "venue" else (remote, local)
    audit.observe(2, journal.reconcile(2, start.balances, *cuts))
    clean = replace(local, cut=3)
    lost = audit.observe(3, journal.reconcile(3, start.balances, clean, clean))
    assert lost.cleared_ns is None and lost.unresolved == ("bid",)
    assert "order identity or terminal conflict" in lost.issues


@pytest.mark.parametrize("remote_only", [False, True])
def test_disputed_terminal_after_working_order_must_be_honored(remote_only):
    empty = replace(start, orders=())
    audit = InhibitAudit(0, Reconciliation(empty, ()))
    audit.observe(2, Reconciliation(replace(start, cut=2), ("gap",)))
    final = replace(bid, remaining=0, state="canceled")
    if remote_only:
        dispute = Reconciliation(replace(start, cut=3), ("venue order bid",), (final,))
    else:
        dispute = Reconciliation(replace(start, cut=3, orders=(final,)), ("gap",))
    audit.observe(3, dispute)
    changed = replace(final, state="rejected")
    lost = audit.observe(4, Reconciliation(replace(start, cut=4, orders=(changed,)), ()))
    assert lost.cleared_ns is None
    assert "order identity or terminal conflict" in lost.issues
    proof = audit.observe(5, Reconciliation(replace(start, cut=5, orders=(final,)), ()))
    assert proof.cleared_ns == 5


def test_disputed_local_order_cannot_change_venue_id_across_gaps():
    empty = replace(start, orders=())
    audit = InhibitAudit(0, Reconciliation(empty, ()))
    audit.observe(2, Reconciliation(replace(start, cut=2), ("gap",)))
    changed = replace(start, cut=3, orders=(replace(bid, oid="other"),))
    audit.observe(3, Reconciliation(changed, ("gap",)))
    final = replace(bid, remaining=0, state="canceled")
    lost = audit.observe(4, Reconciliation(replace(start, cut=4, orders=(final,)), ()))
    assert lost.cleared_ns is None and lost.unresolved == ("bid",)
    assert "order identity or terminal conflict" in lost.issues


def test_pending_ack_survives_another_order_going_missing():
    audit = InhibitAudit(0, Reconciliation(start, ()))
    pending = Order("late", None, "maker", 1, "pending")
    audit.observe(2, Reconciliation(replace(start, cut=2, orders=(bid, pending)), ("gap",)))
    acknowledged = replace(pending, oid="first", state="open")
    incomplete = replace(start, cut=3, orders=(acknowledged,))
    assert audit.observe(3, Reconciliation(incomplete, ())).issues
    wrong = replace(acknowledged, oid="other", remaining=0, state="canceled")
    done = replace(bid, remaining=0, state="canceled")
    changed = replace(start, cut=4, orders=(done, wrong))
    lost = audit.observe(4, Reconciliation(changed, ()))
    assert lost.cleared_ns is None
    assert "order identity or terminal conflict" in lost.issues


@pytest.mark.parametrize("state", ["canceled", "rejected"])
def test_a_finished_order_that_later_gets_its_venue_id_is_no_conflict(state):
    # The OMS cancels an order before it has the venue's ID, then learns it.
    scope = ("a", "SOL")
    empty = replace(start, orders=())
    journal = DropCopy(*scope, 0)
    audit = InhibitAudit(0, journal.reconcile(1, start.balances, empty, empty))
    done = replace(bid, remaining=0, state=state)
    journal.ingest(*scope, done)
    venue = replace(empty, cut=2, orders=(done,))
    oms = replace(venue, orders=(replace(done, oid=None),))
    lost = audit.observe(2, journal.reconcile(2, start.balances, oms, venue))
    assert lost.cleared_ns is None
    agreed = replace(venue, cut=3)
    proof = audit.observe(3, journal.reconcile(3, start.balances, agreed, agreed))
    assert proof.cleared_ns == 3 and not proof.issues


@pytest.mark.parametrize("lots", [5, -5])
@pytest.mark.parametrize("disputed", [True, False])
def test_terminal_execution_cannot_reverse_earlier_side(lots, disputed):
    order = replace(bid, remaining=lots)
    base = replace(start, orders=() if disputed else (order,))
    audit = InhibitAudit(0, Reconciliation(base, ()))
    if disputed:
        audit.observe(1, Reconciliation(replace(base, cut=2), ("oms order",), (order,)))
    done = replace(order, remaining=0, state="filled")
    final = replace(start, cut=3, position=-lots, orders=(done,), fills=(Fill("t", "v", -lots),))
    for cut in (3, 4):
        proof = audit.observe(cut, Reconciliation(replace(final, cut=cut), ()))
        assert proof.cleared_ns is None
        assert proof.unresolved == ("bid",)
        assert proof.working_lots is None


@pytest.mark.parametrize("oms_lots", [5, -5])
def test_both_disputed_sides_survive_a_cancel_before_binding(oms_lots):
    scope = (start.account, start.market)
    journal = DropCopy(*scope, 0)
    empty = replace(start, orders=())
    audit = InhibitAudit(0, journal.reconcile(1, start.balances, empty, empty))
    pending = replace(bid, oid=None, state="pending", remaining=oms_lots)
    oms = replace(start, cut=2, orders=(pending,))
    venue = replace(oms, orders=(replace(pending, remaining=-oms_lots),))
    assert audit.observe(2, journal.reconcile(2, start.balances, oms, venue)).issues

    canceled = replace(pending, state="canceled", remaining=0)
    journal.ingest(*scope, canceled)
    agreed = replace(start, cut=3, orders=(canceled,))
    audit.observe(3, journal.reconcile(3, start.balances, agreed, agreed))

    hit = Fill("t", "v", 1)
    bound = replace(canceled, oid="v")
    for event in (hit, bound):
        journal.ingest(*scope, event)
    final = replace(start, cut=4, orders=(bound,), fills=(hit,), position=1)
    report = journal.reconcile(4, start.balances, final, final)
    assert report.ready
    proof = audit.observe(4, report)
    assert proof.cleared_ns is None and proof.unresolved == ("bid",)
