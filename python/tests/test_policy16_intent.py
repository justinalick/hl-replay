import json
from decimal import Decimal

import pytest

import hyperghost as hg
from hyperghost.policies import compare


@pytest.fixture(scope="module")
def replay():
    return hg.NodeReplay(**hg.node_fixture_paths("xyz:GOLD"))


def report(replay, size, limit):
    return compare(replay, side="buy", size=size, limit=limit, start=20, deadline=60)


def test_decimal_limit_uses_the_native_price_for_fallback(replay):
    assert json.loads(json.dumps(report(replay, 0.02, Decimal("6000")))) == report(replay, 0.02, 6000)


def test_native_grid_keeps_json_values(replay):
    np = pytest.importorskip("numpy")
    assert json.loads(json.dumps(report(replay, np.int16(1), np.int16(6000)))) == report(replay, 1, 6000)
