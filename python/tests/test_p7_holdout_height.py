"""Selection must score GTC twins at the height where they arrived."""

import pytest
from test_p7_own_height import make_replay

from hyperghost import selection


@pytest.mark.parametrize("paid", [(), (1,), (2,), (1, 2)])
@pytest.mark.parametrize("tie", [True, False])
def test_holdout_uses_paid_height(tmp_path, paid, tie):
    replay = make_replay(tmp_path, paid, tie)
    report = selection.audit(replay, include_trace=True)
    assert report["coverage"] == {"included" if 1 in paid else "crossed": 1}
    [order] = report["trace"]["orders"]
    assert order["actual"] == 100
    assert order["predicted"] == (0 if 1 in paid else 100)
