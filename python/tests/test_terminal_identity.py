from dataclasses import replace

import pytest

from hyperghost.account import DropCopy, Order, Snapshot


@pytest.mark.parametrize("state", ["canceled", "rejected"])
def test_terminal_order_can_learn_one_venue_id(state):
    journal = DropCopy("desk", "SOL", 0)
    initial = Order("c", None, "mm", 0, state)
    known = replace(initial, oid="v")
    for event in (initial, known, known):
        journal.ingest("desk", "SOL", event)
    snap = Snapshot("desk", "SOL", 1, 0, (("USD", 100),), (known,), ())
    assert journal.reconcile(1, snap.balances, snap, snap).ready
    for change in (dict(oid="other"), dict(oid=None), dict(strategy="other"),
                   dict(state="open", remaining=1)):
        check = DropCopy("desk", "SOL", 0)
        changed = replace(known, **change)
        for event in (initial, known, changed):
            check.ingest("desk", "SOL", event)
        bad = replace(snap, orders=(changed,))
        assert "order conflict c" in check.reconcile(1, bad.balances, bad, bad).issues


def test_late_id_still_checks_side_after_cancel_zeroed_leaves():
    from hyperghost.account import Fill

    journal = DropCopy("desk", "SOL", 0)
    pending = Order("c", None, "mm", 10, "pending")
    initial = replace(pending, state="canceled", remaining=0)
    known = replace(initial, oid="v")
    wrong = Fill("trade", "v", -2)
    for event in (pending, wrong, initial, known):
        journal.ingest("desk", "SOL", event)
    snap = Snapshot("desk", "SOL", 1, -2, (("USD", 100),), (known,), (wrong,))
    assert "side conflict v" in journal.reconcile(1, snap.balances, snap, snap).issues
