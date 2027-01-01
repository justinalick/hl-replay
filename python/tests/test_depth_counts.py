import pytest

import hyperghost as hg
from hyperghost.metrics import depth_survival


@pytest.fixture(scope="module")
def replay():
    return hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))


@pytest.mark.parametrize("key", ["blocks", "levels", "every"])
@pytest.mark.parametrize("value", [True, 1.5, float("nan")])
def test_depth_survival_requires_whole_counts(replay, key, value):
    with pytest.raises(ValueError, match="integer"):
        depth_survival(replay, **{key: value})


def test_depth_survival_supports_index_objects_on_both_paths(replay):
    class Adapter:
        events = replay.events
        book_at = replay.book_at

    class Count:
        def __index__(self):
            return 2

    expected = depth_survival(replay, blocks=2, levels=2, every=2)
    for source in (replay, Adapter()):
        assert depth_survival(source, blocks=Count(), levels=Count(), every=Count()).equals(expected)
