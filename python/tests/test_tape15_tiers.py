"""Malformed market definitions should surface a validation error."""

import pytest

from hyperghost.market_history import Definition


def definition(tiers):
    return Definition(
        "dex:ES", "a", 1, 10, 100, 1, 1, "USD", -2, 10, 1000, tiers
    )


@pytest.mark.parametrize("tiers", [
    [[]], [[], [500, 5]], [[0]], [[0, 10, 20]], [[0, 10], []], [None],
])
def test_tier_rows_must_have_a_floor_and_maximum(tiers):
    with pytest.raises(ValueError):
        definition(tiers)


def test_base_floor_required_and_valid_rows_snapshotted():
    for tiers in ([], [[1, 10]]):
        with pytest.raises(ValueError, match="need base tier"):
            definition(tiers)
    source = [[0, 10], [500, 5]]
    rule = definition(iter(source))
    source[0].clear()
    assert rule.tiers == ((0, 10), (500, 5))
