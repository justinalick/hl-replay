import pytest

from hyperghost.portfolio_margin import Margin


@pytest.mark.parametrize("tiers", [[(0, -2)], [(0, 2), (100, 5)], [(1, 2)]])
def test_one_shot_pool_assignments_cannot_skip_leverage_checks(tiers):
    with pytest.raises(ValueError, match="invalid leverage tiers"):
        Margin({"cross": 10}, iter([("X", "cross")]), {"X": tiers}, {"X": 10})


def test_pair_sequence_and_iterator_use_the_same_market_names():
    pairs = [("X", "cross")]
    for pools in (pairs, iter(pairs)):
        margin = Margin({"cross": 10}, pools, {"X": [(0, 2)]}, {"X": 10})
        assert margin.pools == {"X": "cross"}
