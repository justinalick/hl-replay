import pytest

import hyperghost as hg
from hyperghost.execution import request


def test_empty_time_batch_checks_options_without_pricing():
    session = hg.NodeReplay(**hg.node_fixture_paths("SOL"))._session
    for options in (request("sideways", size=1), request("buy", size=-1),
                    request("buy", size=1, limit_bps=10001), request("sell", quote_budget=10)):
        for times in ([], [0]):
            with pytest.raises(ValueError):
                session.cost_times_json(options, times)
    assert session.cost_times_json(request("buy", size=1, limit_bps=50), []) == "[]"
