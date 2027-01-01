"""Identify the observation window even when the private trace is absent."""
import hyperghost as hg
from hyperghost.selection import audit


def test_report_identifies_the_observations_and_eligibility_rule():
    for replay in (hg.OxfordReplay(*hg.fixture_paths()), hg.NodeReplay(**hg.node_fixture_paths())):
        result = audit(replay, count=3)
        first, last = replay.top_of_book()[[0, -1]]["ts_ns"].to_list()
        window = result["window"]
        assert (window["first_ts_ns"], window["last_ts_ns"]) == (first, last)
        assert window["source"] == replay._source
        assert window["unknown_is_cancel"] is isinstance(replay, hg.NodeReplay)
        assert window["first_height"] == replay._first_last()[0]
        assert window["last_height"] == replay._first_last()[2]
        assert "trace" not in result
