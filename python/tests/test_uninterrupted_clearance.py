from dataclasses import replace

import pytest
from hyperghost.account import Fill, Order, Reconciliation, Snapshot
from hyperghost.withdrawal import InhibitAudit


@pytest.mark.parametrize("status,expected", [("filled", 9), ("canceled", 9), ("rejected", 1)])
def test_intervening_activity_restarts_clear_period_once(status, expected):
    base = Snapshot("desk", "SOL", 1, 0, (("USD", 1),), (), ())
    audit = InhibitAudit(0, Reconciliation(base, ()))
    assert audit.observe(1, Reconciliation(replace(base, cut=2), ())).cleared_ns == 1
    order = Order("c", "v", "mm", 0, status)
    trades = (Fill("t", "v", 5),) if status == "filled" else ()
    final = replace(base, cut=3, orders=(order,), fills=trades, position=5 if trades else 0)
    assert audit.observe(9, Reconciliation(final, ())).cleared_ns == expected
    assert audit.observe(10, Reconciliation(replace(final, cut=4), ())).cleared_ns == expected


def test_late_execution_on_known_order_restarts_timer():
    done = Order("c", "v", "mm", 0, "canceled")
    base = Snapshot("desk", "SOL", 1, 0, (("USD", 1),), (done,), ())
    audit = InhibitAudit(0, Reconciliation(base, ()))
    assert audit.observe(1, Reconciliation(replace(base, cut=2), ())).cleared_ns == 1
    final = replace(base, cut=3, fills=(Fill("t", "v", 2),), position=2)
    assert audit.observe(8, Reconciliation(final, ())).cleared_ns == 8
