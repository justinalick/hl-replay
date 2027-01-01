"""Funding clocks cannot be rounded across a fill."""

from types import SimpleNamespace

import pytest

from hyperghost import backtest


@pytest.mark.parametrize("invalid", [True, -1, 3600000.5, "3_600_000", 2**64, None])
def test_payment_requires_an_exact_millisecond(invalid):
    with pytest.raises(ValueError, match="milliseconds"):
        backtest._rates([{"time": invalid, "fundingRate": "0.0001"}], "SOL")


def test_payment_clock_and_rate_at_a_fill_boundary():
    hour = backtest._HOUR_NS
    sim = SimpleNamespace(fills={"block": [0], "side": ["bid"], "sz": [1]})
    ts = [hour, hour + 1_000_000]
    rate = {"time": "3600001", "fundingRate": "0.001"}
    paid, times = backtest._funding(ts, [100, 101], sim, [rate], "SOL")
    assert times == ts[1:] and paid[0]["pnl"] == -0.1
    assert backtest._funding(ts, [100, 101], sim, [dict(rate, time=3600000)], "SOL") == ([], [])
    with pytest.raises(ValueError, match="fraction"):
        backtest._rates([dict(rate, fundingRate=False)], "SOL")
