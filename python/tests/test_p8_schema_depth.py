"""Wide depth samples must preserve the FIFO order of each queue."""

from polars.testing import assert_frame_equal

import hyperghost as hg
from hyperghost import metrics


def test_wide_depth_matches_frame_replay_across_batches():
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))

    class FrameReplay:
        events = replay.events
        book_at = replay.book_at

    options = dict(blocks=3, levels=40, every=11)
    expected = metrics.depth_survival(FrameReplay(), **options)
    assert expected.height > 512
    assert_frame_equal(metrics.depth_survival(replay, **options), expected, check_exact=True)
