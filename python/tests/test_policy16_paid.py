import json
from decimal import Decimal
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


def test_decimal_break_even_is_json_ready(run):
    result = run(Decimal("1.2345"))
    row = result["rows"][-1]
    assert row["placement"] > 0
    assert row["conditional_break_even_bps"] == 0
    assert json.loads(json.dumps(result)) == run(1.2345)


def test_numpy_rate_is_json_ready(run):
    np = pytest.importorskip("numpy")
    assert json.loads(json.dumps(run(np.uint16(7)))) == run(7)
