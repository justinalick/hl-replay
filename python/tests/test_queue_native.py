"""Compare native observations with the FIFO frame implementation."""

import pytest
from polars.testing import assert_frame_equal

import hyperghost as hg
from hyperghost import metrics


@pytest.mark.parametrize("market", ["SOL", "xyz:GOLD", "BTC"])
def test_queue_fill_matches_priority_and_tied_ranks(market, monkeypatch):
    replay = (hg.OxfordReplay(*hg.fixture_paths()) if market == "BTC"
              else hg.NodeReplay(**hg.node_fixture_paths(market)))
    events, seed = metrics._frames(replay)
    if market == "SOL":
        assert events["insert_before"].is_not_null().any()
    monkeypatch.setattr(replay, "events", lambda: pytest.fail("exported all events"))
    for ms, bins in [(5000, 10), (0.0000001, 17)]:
        expected = metrics._curve(events, seed, int(ms * 1e6), bins)
        actual = metrics.queue_fill_curve(replay, horizon_ms=ms, bins=bins)
        assert_frame_equal(actual, expected, check_exact=True)
    truncated = metrics.queue_fill_curve(replay, horizon_ms=10**12)
    assert truncated.is_empty() and truncated.schema == expected.schema


def test_queue_fill_empty_session_and_public_arguments():
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))
    replay._session = replay._session.without_events()
    with pytest.raises(ValueError, match="no events"):
        metrics.queue_fill_curve(replay)
    for args in [{"horizon_ms": 0}, {"bins": 0}]:
        with pytest.raises(ValueError, match="horizon_ms"):
            metrics.queue_fill_curve(replay, **args)
