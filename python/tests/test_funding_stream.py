"""Funding reads only enough fills to value the eligible payments."""

from hyperghost import backtest


def test_funding_stops_at_last_cut(monkeypatch):
    hour = backtest._HOUR_NS
    ts = [1, hour, hour, 2 * hour, 2 * hour + 1]
    mids = [100, 101, 102, 103, 104]

    def fills(sim):
        yield 0, 1.0, 1.0
        yield 1, 1.0, 2.0
        yield 2, 1.0, 3.0
        yield 3, -3.0, 0.0
        raise AssertionError("read past the last payment")

    monkeypatch.setattr(backtest, "_fill_positions", fills)
    rates = [{"time": h * hour // 10**6, "fundingRate": 0.001} for h in (1, 2)]
    paid, hours = backtest._funding(ts, mids, None, rates, "X")
    assert hours == [hour, 2 * hour]
    assert [(p["position"], p["px"]) for p in paid] == [(1.0, 100), (3.0, 102)]


def test_no_fill_scan_without_a_payment():
    assert backtest._funding([1, 2], [100, 101], None, None, "X") == ([], [])
