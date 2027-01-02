"""Canonical decimal lot sizes must survive the trip through a Python float."""

from math import inf, nextafter

import pytest

import hyperghost as hg


def test_exact_large_lots_round_trip_through_submit_and_modify():
    replay = hg.OxfordReplay(*hg.fixture_paths())
    size = 262144.29262
    assert size * 100_000 != 26_214_429_262
    assert replay._session.size_units(size) == (26_214_429_262, 5)

    class Large(hg.Strategy):
        def on_start(self, ctx):
            first = ctx.submit("bid", 100, size)
            ctx.modify(first, 101, size)

    orders = replay.simulate(Large()).orders
    assert orders["sz"].to_list() == [size, size]


def test_adjacent_floats_are_not_grid_points():
    replay = hg.OxfordReplay(*hg.fixture_paths())
    for direction in (0, inf):
        with pytest.raises(ValueError, match="positive multiple"):
            replay._session.size_units(nextafter(262144.29262, direction))


@pytest.mark.parametrize("lots", [3_775_979_043_143_475, 4_103_769_793_231_229])
def test_half_unit_product_uses_the_round_trip_candidate(lots):
    replay = hg.OxfordReplay(*hg.fixture_paths())
    size = lots / 100_000
    assert abs(size * 100_000 - lots) == 0.5
    assert replay._session.size_units(size) == (lots, 5)
