"""Policy clocks must use the same block counts as the simulator."""

import json

import hyperghost as hg
import pytest
from hyperghost.policies import compare


@pytest.fixture(scope="module")
def btc():
    return hg.OxfordReplay(*hg.fixture_paths())


def test_narrow_latency_cannot_collapse_slice_times(btc):
    np = pytest.importorskip("numpy")
    args = dict(side="buy", size=0.01, limit=90500, start=30, deadline=160, slices=20)
    expected = compare(btc, latency=2, **args)
    actual = compare(btc, latency=np.uint8(2), **args)
    slices = actual["rows"][1]
    assert slices["submitted"] == 20
    assert slices["completion_block"] == 160
    assert json.loads(json.dumps(actual)) == expected


def test_index_like_clocks_are_snapshotted_once(btc):
    class Block:
        def __init__(self, n):
            self.n = n

        def __index__(self):
            n, self.n = self.n, None
            assert n is not None
            return n

    args = dict(side="buy", size=0.002, limit=90500)
    assert compare(btc, start=Block(30), deadline=Block(60), latency=Block(2), **args) == compare(
        btc, start=30, deadline=60, latency=2, **args
    )


def test_narrow_latency_cannot_shortcut_fallback_window(btc):
    np = pytest.importorskip("numpy")
    # 80 blocks are insufficient to accommodate three 50-block actions.
    with pytest.raises(ValueError, match="insufficient"):
        compare(btc, side="buy", size=0.01, limit=90500, start=30, deadline=110, latency=np.int8(50))
