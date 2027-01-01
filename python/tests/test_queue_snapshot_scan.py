from decimal import Context, Decimal, localcontext

import pytest

from hyperghost import queue_decision as queue


def test_locate_keeps_only_the_selected_level_after_finding_the_order(monkeypatch):
    class CountingContext(Context):
        additions = 0

        def add(self, *args):
            CountingContext.additions += 1
            return super().add(*args)

    monkeypatch.setattr(queue, "Context", CountingContext)
    rows = [("bid", 100, 1, "0.001"), ("bid", 100, 2, 5000)]
    rows.extend(("ask", i, i, 1) for i in range(100, 2100))
    rows.append(("bid", 100, 3, "0.002"))
    with localcontext() as ctx:
        ctx.prec = 3
        assert queue.locate(iter(rows), 2) == queue.Place(
            "bid", Decimal(100), Decimal(5000), Decimal("0.001"), Decimal("0.002")
        )
    assert CountingContext.additions <= 3


@pytest.mark.parametrize(
    "invalid", [("ask", 101, 1, 1), ("ask", 101, 2, 1), ("ask", 101, 3, 0)]
)
def test_locate_still_checks_the_tail_for_invalid_orders(invalid):
    rows = [("bid", 100, 1, 1), ("ask", 102, 2, 2), invalid]
    with pytest.raises(ValueError, match="invalid order"):
        queue.locate(iter(rows), 1)


def test_locate_preserves_id_lookup_near_the_float_precision_limit():
    np = pytest.importorskip("numpy")
    oid = 2**53
    rows = [("bid", 100, oid + 1, 1), ("ask", 101, oid, 3)]
    # A direct comparison can round the first ID to the second one.
    assert queue.locate(rows, np.float64(oid)) == queue.locate(rows, oid)
