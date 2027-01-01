"""Reject invalid metric requests before reading the recording."""

import pytest

from hyperghost import metrics


@pytest.mark.parametrize("horizons", ["100", "123", b"100", [True], ["10"], [float("inf")]])
def test_markout_horizons_require_a_sequence_of_durations(horizons):
    with pytest.raises(ValueError, match="horizons_ms"):
        metrics.markouts(None, horizons_ms=horizons)


def test_markout_horizon_generator_keeps_repeats():
    import hyperghost

    replay = hyperghost.NodeReplay(**hyperghost.node_fixture_paths("xyz:GOLD"))
    rows = metrics.markouts(replay, horizons_ms=iter([1, 2, 1]))
    assert rows["horizon_ms"].head(3).to_list() == [1, 2, 1]
