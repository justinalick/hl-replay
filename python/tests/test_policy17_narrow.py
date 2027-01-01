from pathlib import Path

import pytest

import hyperghost as hg
from hyperghost.policies import compare


@pytest.fixture(scope="module")
def run():
    paths = hg.node_fixture_paths("xyz:GOLD")
    rates = hg.read_replica(next(Path(paths["diffs"]).parent.glob("*replica*")), 110003)
    replay = hg.NodeReplay(**paths)

    def paid(rate):
        return compare(replay, side="buy", size=0.02, limit=6000, start=20, deadline=60,
                       rates=rates, priority_bps=[rate])

    return paid


@pytest.mark.parametrize("kind,value,charged", [
    ("float16", 1.234375, 1.2344), ("float16", 8, 8), ("float32", 0.1, 0.1),
])
def test_narrow_rate_matches_charged_grid(run, kind, value, charged):
    np = pytest.importorskip("numpy")
    with np.errstate(over="raise"):
        actual = run(getattr(np, kind)(value))
    assert actual["rows"][-1]["placement"] > 0
    assert actual == run(charged)


def test_narrow_rate_still_rejects_off_grid_inputs(run):
    np = pytest.importorskip("numpy")
    with pytest.raises(ValueError, match="invalid priority rate"):
        run(np.float32(1.23456))
