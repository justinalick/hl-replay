import json

import pytest

import hyperghost as hg
from hyperghost.execution import request
from hyperghost.research import quality


@pytest.mark.parametrize("coin", ["BTC", "xyz:GOLD"])
def test_sampled_costs_match_independent_walks_in_quiet_intervals(coin):
    replay = (hg.OxfordReplay(*hg.fixture_paths()) if coin == "BTC"
              else hg.NodeReplay(**hg.node_fixture_paths(coin)))
    first, second = replay.top_of_book()["ts_ns"][:2]
    times = [first, first, second - 1, second, second + 1]
    rows = json.loads(replay._session.cost_times_json(request("buy", quote_budget=5000), times))
    assert [dict(row, market=coin) for row in rows] == [
        replay.cost("buy", time_ns=t, quote_budget=5000) for t in times
    ]
    with pytest.raises(ValueError, match="ordered"):
        replay._session.cost_times_json(request("buy", quote_budget=5000), times[::-1])

    feed = [{"ts_ns": first, "px": 100}]
    expected = quality(replay, budget=5000, reference=feed, samples=4)
    original = replay.cost
    calls = []

    def overridden(*args, **kwargs):
        calls.append(kwargs["time_ns"])
        return original(*args, **kwargs)

    replay.cost = overridden
    assert quality(replay, budget=5000, reference=feed, samples=4) == expected
    assert calls == [obs["time_ns"] for obs in expected["observations"]]


def test_legacy_session_without_batch_method_keeps_its_single_cost_path():
    replay = hg.OxfordReplay(*hg.fixture_paths())
    expected = quality(replay, budget=100, samples=2)
    session = replay._session

    class Adapter:
        def __getattr__(self, name):
            if name == "cost_times_json":
                raise AttributeError(name)
            return getattr(session, name)

    replay._session = Adapter()
    assert quality(replay, budget=100, samples=2) == expected
