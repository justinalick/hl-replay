import pytest

from hyperghost.account import DropCopy, Fill, Order, Snapshot


@pytest.mark.parametrize("early", [True, False])
def test_rejected_execution_is_latched_in_either_order(early):
    journal = DropCopy("desk", "SOL", 0)
    fill = Fill("trade", "oid", 3)
    reject = Order("c", "oid", "mm", 0, "rejected")
    for event in ((fill, reject) if early else (reject, fill)):
        journal.ingest("desk", "SOL", event)
    journal.ingest("desk", "SOL", fill)
    for cut in (1, 2):
        snap = Snapshot("desk", "SOL", cut, 3, (("USD", 100),), (reject,), (fill,))
        report = journal.reconcile(cut, snap.balances, snap, snap)
        assert report.issues == ("execution on rejected order oid",)
        assert report.observed.position == 3


def test_early_partial_fill_can_precede_cancellation_and_unrelated_rejection():
    journal = DropCopy("desk", "SOL", 0)
    fill = Fill("trade", "oid", 3)
    orders = (Order("c", "oid", "mm", 0, "canceled"),
              Order("d", "other", "mm", 0, "rejected"))
    for event in (fill, *orders):
        journal.ingest("desk", "SOL", event)
    snap = Snapshot("desk", "SOL", 1, 3, (("USD", 100),), orders, (fill,))
    assert journal.reconcile(1, snap.balances, snap, snap).ready
