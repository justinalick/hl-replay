"""Window endpoints come from retained events without exporting columns."""

import pytest

import hyperghost as hg


@pytest.mark.parametrize("market", ["BTC", "SOL", "xyz:GOLD"])
def test_event_bounds_match_retained_table(market):
    replay = (hg.OxfordReplay(*hg.fixture_paths()) if market == "BTC"
              else hg.NodeReplay(**hg.node_fixture_paths(market)))
    events = replay.events()
    expected = tuple(events[col][i] for i in (0, -1) for col in ("height", "ts_ns"))
    assert replay._session.event_bounds() == replay._first_last() == expected
    assert replay._session.without_events().event_bounds() is None
