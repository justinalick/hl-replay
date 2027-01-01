"""A narrow unmatched tail must survive proportional allocation."""
import pytest
from hyperghost.selection import _score


@pytest.mark.parametrize("larger,bucket", [("actual", "missed"), ("predicted", "excess")])
@pytest.mark.parametrize("total", [2**53 + 1, 2**63 - 1, 2**64 - 1])
def test_proportional_one_lot_remainder(larger, bucket, total):
    order = dict(oid=1, excluded=None, actual=total - 1, predicted=total - 1, sign=1)
    order[larger] = total
    trace = dict(marks=[[0, 198], [1, 200], [1000001, 202]], divisor=1, orders=[order])
    for source in ("actual", "predicted"):
        trace[source] = [[1, 1, 100, order[source], 0]]
    for allocation in ("fifo", "proportional"):
        score = _score(trace, 1, allocation, "after", "predicted", 0)
        assert score[bucket]["lots"] == 1
        assert score[bucket]["gross"] == 1
        assert score["captured"]["lots"] == score["sim_matched"]["lots"] == total - 1
        assert score["gross_error"]["timing"] == 0
