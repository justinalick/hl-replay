"""Projected marks agree with the public book across data sources."""

import pytest

import hyperghost as hg
from hyperghost import backtest, kit


@pytest.mark.parametrize("coin", ["SOL", "xyz:GOLD", None])
def test_native_marks_match_public_book(coin):
    r = hg.NodeReplay(**hg.node_fixture_paths(coin)) if coin else hg.OxfordReplay(*hg.fixture_paths())
    frame = r.top_of_book()
    times = frame["ts_ns"].to_list()
    for previous in (None, 123.5):
        expected = kit._mids_from_top(frame, previous)
        assert r._session._marks(previous, True) == (times, expected)
        assert kit._mids(r, previous) == expected
        assert backtest._marks(r, previous) == (times, expected)
    r.top_of_book = lambda: frame.head(1)
    assert kit._mids(r) == kit._mids_from_top(frame.head(1), None)
