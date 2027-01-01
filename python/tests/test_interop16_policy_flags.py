"""Fixed-width flags must not turn into policy controls."""

import pytest
from hyperghost.policies import compare


@pytest.mark.parametrize("field", ["start", "deadline", "latency", "slices", "maker_bps", "taker_bps"])
def test_policy_rejects_numpy_flags_before_reading_the_book(field):
    np = pytest.importorskip("numpy")
    args = dict(side="buy", size=0.002, limit=90500, start=30, deadline=60)
    args[field] = np.bool_(True)
    with pytest.raises(ValueError, match=field):
        compare(None, **args)
