"""Event statistics need no snapshot of the starting book."""

import polars as pl
import pytest
from polars.testing import assert_frame_equal

import hyperghost
from hyperghost import metrics


@pytest.mark.parametrize("metric", [metrics.order_lifetimes, metrics.cancel_to_fill])
def test_event_statistic_skips_seed_book(metric, monkeypatch):
    replay = hyperghost.NodeReplay(**hyperghost.node_fixture_paths("xyz:GOLD"))
    expected = metric(replay)
    monkeypatch.setattr(replay, "book_at", lambda **kw: pytest.fail("exported an unused seed book"))
    assert_frame_equal(metric(replay), expected, check_exact=True)
    monkeypatch.setattr(replay, "events", lambda: pl.DataFrame())
    with pytest.raises(ValueError, match="no events"):
        metric(replay)
