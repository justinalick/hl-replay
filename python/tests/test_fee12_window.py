"""Do not combine simulator fills with another replay's marks."""

import pytest

import hyperghost as h
from hyperghost import backtest


@pytest.mark.parametrize("report", [backtest.funding, backtest.interval])
def test_empty_strategy_still_has_a_specific_market_and_window(report):
    btc = h.OxfordReplay(*h.fixture_paths())
    sol = h.NodeReplay(**h.node_fixture_paths())
    sim = btc.simulate(h.Strategy())
    assert report(btc, sim, rates=[])["net"] == 0
    with pytest.raises(ValueError, match="market"):
        report(sol, sim, rates=[])
    window = sim.assumptions["window"]
    for field in ["first_ts_ns", "last_ts_ns", "blocks"]:
        window[field] += 1
        with pytest.raises(ValueError, match="window"):
            report(btc, sim, rates=[])
        window[field] -= 1
