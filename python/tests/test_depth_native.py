"""Check both replay cursors against the original frame calculation."""

import pytest
from polars.testing import assert_frame_equal

import hyperghost as hg
from hyperghost import metrics


@pytest.mark.parametrize("market", ["SOL", "xyz:GOLD", "BTC"])
def test_native_depth_matches_book_rebuilt_from_rows(market, monkeypatch):
    replay = (hg.OxfordReplay(*hg.fixture_paths()) if market == "BTC"
              else hg.NodeReplay(**hg.node_fixture_paths(market)))
    events, seed = metrics._frames(replay)
    monkeypatch.setattr(replay, "events", lambda: pytest.fail("exported the full event frame"))
    for n, k, step in [(10, 1, 1), (20, 5, 100)]:
        expected = metrics._survival(events, seed, n, k, step)
        result = metrics.depth_survival(replay, blocks=n, levels=k, every=step)
        assert_frame_equal(result, expected, check_exact=True)
    # Never emit a sample without a complete horizon.
    empty = metrics.depth_survival(replay, blocks=2**70)
    assert empty.is_empty() and empty.schema == expected.schema


def test_depth_custom_replay_uses_frame_contract():
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))

    class Wrapper:
        events = replay.events
        book_at = replay.book_at

    assert_frame_equal(metrics.depth_survival(Wrapper(), every=50),
                       metrics.depth_survival(replay, every=50), check_exact=True)
    for key in ("blocks", "levels", "every"):
        with pytest.raises(ValueError, match="at least 1"):
            metrics.depth_survival(replay, **{key: 0})
