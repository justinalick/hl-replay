"""An accepted integer delay must also survive result and config export."""

import json

import pytest

import hyperghost as hg


class Blocks:
    def __index__(self):
        return 3


def test_integer_like_delay_roundtrips_through_json():
    delays = hg.Delays(cancel=Blocks(), alo=2, taker=1)
    assert delays.draw(4, 50, "cancel") == 3
    saved = json.loads(json.dumps(delays.to_dict()))
    assert saved == {"cancel": 3, "alo": 2, "taker": 1}
    assert hg.Delays.from_dict(saved).describe() == delays.describe()
    with pytest.raises(TypeError):
        hg.Delays(cancel=1.5, alo=2, taker=1)


def test_numpy_delay_in_simulation_report():
    np = pytest.importorskip("numpy")
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))
    delays = hg.Delays(cancel=np.int64(1), alo=np.uint32(2), taker=np.int32(3))
    result = replay.simulate(hg.Strategy(), latency=delays)
    report = json.loads(json.dumps(result.assumptions))["options"]["delays"]
    assert report["alo"] == {"constant": 2}
