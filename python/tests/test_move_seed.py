"""Each replay from a verified seed must remain independent."""

import pytest
from polars.testing import assert_frame_equal

import hyperghost as hg


@pytest.mark.parametrize("coin", ["SOL", "xyz:GOLD"])
def test_reused_verified_seed(coin):
    r = hg.NodeReplay(**hg.node_fixture_paths(coin))
    start, end = r._session.node_bounds
    seed = r.book_at(block=start)
    assert seed.height
    blocks = r.top_of_book()
    assert r.book_at(block=end).height == blocks["resting"][-1]
    assert_frame_equal(seed, r.book_at(block=start))
    assert_frame_equal(blocks, r.top_of_book())
