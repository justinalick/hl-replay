"""A missing window cannot end a run successfully."""

import pytest

import hyperghost as hg


@pytest.mark.parametrize("trailing", [True, False])
def test_missing_node_window_does_not_truncate_results(trailing):
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))
    windows = [replay, None]
    if not trailing:
        windows.append(replay)
    with pytest.raises(TypeError, match="NoneType"):
        hg.simulate_segments(iter(windows), hg.Strategy())
