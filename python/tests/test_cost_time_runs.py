import json

import pytest

import hyperghost as hg
from hyperghost.execution import request


@pytest.mark.parametrize("coin", ["BTC", "SOL"])
def test_time_batch_matches_scalar_across_repeated_books(coin):
    replay = (hg.OxfordReplay(*hg.fixture_paths()) if coin == "BTC"
              else hg.NodeReplay(**hg.node_fixture_paths(coin)))
    a, b, c = sorted(set(replay.top_of_book()["ts_ns"]))[:3]
    times = [0, 0, a - 1, a, a, b - 1, b, c, c + 1]
    options = request("buy", size=1)
    session = replay._session
    single = [session.cost_json(options, None, t) for t in times]
    batch = session.cost_times_json(options, times)
    assert batch == "[" + ",".join(single) + "]"
    # Chunk boundaries can split both an undated seed and a quiet interval.
    rows = json.loads(batch)
    for i in (1, 5):
        assert rows == (json.loads(session.cost_times_json(options, times[:i]))
                        + json.loads(session.cost_times_json(options, times[i:])))
    rows[3]["market"] = "changed"
    assert "market" not in rows[4]
