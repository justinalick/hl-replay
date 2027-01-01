import pytest
from hl_market.execution import walk


@pytest.mark.parametrize("side", ["BUY", "bid", "", None])
def test_invalid_side_does_not_walk_bids(side):
    data = {"bids": [[99, 1]], "asks": [[101, 2]]}
    with pytest.raises(ValueError, match="side"):
        walk(data, side, 2)
    assert walk(data, "buy", 2) == [(101, 2)]
    assert walk(data, "sell", 2) == [(99, 1)]
