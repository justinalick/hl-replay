"""Reject invalid metric requests before reading the recording."""

import pytest

from hyperghost import metrics


@pytest.mark.parametrize("bins", [False, True, 1.5, float("nan"), float("inf"), "2"])
def test_queue_bins_require_integer_counts(bins):
    with pytest.raises(ValueError, match="bins"):
        metrics.queue_fill_curve(None, bins=bins)


@pytest.mark.parametrize("horizon", [True, False, float("nan"), float("inf"), "1"])
def test_queue_horizon_requires_a_duration(horizon):
    with pytest.raises(ValueError, match="horizon"):
        metrics.queue_fill_curve(None, horizon_ms=horizon)


def test_queue_bins_accept_integer_like_counts():
    import hyperghost

    class Bins:
        def __index__(self):
            return 3

    replay = hyperghost.NodeReplay(**hyperghost.node_fixture_paths("xyz:GOLD"))
    assert metrics.queue_fill_curve(replay, bins=Bins()).equals(metrics.queue_fill_curve(replay, bins=3))
