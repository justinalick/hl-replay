import json

import hyperghost as hg
from hyperghost.execution import request


def test_duplicate_cost_series_matches_independent_chunks():
    replay = hg.NodeReplay(**hg.node_fixture_paths("SOL"))
    session = replay._session
    start = session.node_bounds[0]
    heights = [start + i for i in (3, 0, 2, 1, 0, 3, 2)]
    options = request("buy", quote_budget="2500")
    single = [session.cost_series_json(options, [h])[1:-1] for h in heights]
    batch = session.cost_series_json(options, heights)
    assert batch == "[" + ",".join(single) + "]"
    rows = json.loads(batch)
    rows[0]["capacity_from_mid"][0]["quote"] = "changed"
    assert rows[5]["capacity_from_mid"][0]["quote"] != "changed"
