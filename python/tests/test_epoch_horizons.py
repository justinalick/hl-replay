import pytest
from hyperghost.selection import _score


@pytest.mark.parametrize("clock,offset", [("after", 129), ("asof", 1)])
def test_epoch_mark_on_exact_boundary(clock, offset):
    t = 1_780_000_000_000_000_000 + offset
    trade = [[1, t, 100, 1, 0]]
    trace = {
        "marks": [[t, 200], [t + 1_000_000, 202], [t + 2_000_000, 180]],
        "divisor": 1,
        "orders": [dict(oid=1, excluded=False, actual=1, predicted=1, sign=1)],
        "actual": trade,
        "predicted": trade,
    }
    for horizon in (1, 1.0):
        result = _score(trace, horizon, "fifo", clock, "predicted", 0)
        assert result["actual"]["gross"] == 1
    with pytest.raises(ValueError):
        _score(trace, 0.0000001, "fifo", clock, "predicted", 0)
