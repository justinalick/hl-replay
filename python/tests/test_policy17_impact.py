import json

import pytest

import hyperghost as hg
from hyperghost.policies import compare


@pytest.mark.parametrize("enabled", [True, False])
def test_impact_report_uses_json_boolean(enabled):
    np = pytest.importorskip("numpy")
    replay = hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))
    args = dict(side="buy", size=0.02, limit=6000, start=20, deadline=60)
    expected = compare(replay, impact=enabled, **args)
    actual = compare(replay, impact=np.bool_(enabled), **args)
    assert actual["impact"] is enabled
    assert json.loads(json.dumps(actual)) == expected
